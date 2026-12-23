//! `lite-calendar --widgets`: the "Today" desktop widget (LiteAura's
//! `widget.js`).
//!
//! One process draws every placed `today` widget on its own bottom-layer
//! surface (see `lite_core::widgets::Host`). Sizes:
//!
//! - 2x2: the date, its number large, over today's events;
//! - 2x3: the same with the next six days, grouped by day;
//! - 4x3: the events beside a mini month (today on a disc, a dot in the colour of a
//!   day's first event).
//!
//! Each event lies on its calendar's colour, with its title, its time and place;
//! what is over today is dimmed and dropped first when rows do not fit, then
//! the latest rows, and the head counts what was left out ("+N"). A tap on an
//! event opens the window on it (`open <id> <date>`), anywhere else opens the
//! app. Data is read again on `refresh` (the app sends it after each change)
//! and every minute.
//!
//! The process also wakes at the next reminder and starts the app with
//! `remind` when it is not running, so reminders fire with no window open.

use std::time::{Duration, Instant};

use chrono::{Datelike, Local, NaiveDate, Timelike};

use lite_calendar_core::reminders;
use lite_calendar_core::store::{self, RangeQuery};
use lite_compat::Db;
use lite_core::widgets::{self as lw, Host, Item as Placed};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_circle, fill_rrect};
use lite_ui::color::{fade, mix};
use lite_ui::widget;
use lite_ui::{i18n, inside, theme, Canvas, Text, Weight, R};

use crate::model::{self, Item};
use crate::{icons, APP, USER};

const REFRESH: Duration = Duration::from_secs(60);
const AHEAD_DAYS: i64 = 7;
const ROW_H: f32 = 36.0;
const ROW_GAP: f32 = 6.0;
const DAY_LABEL_H: f32 = 16.0;
const GROUP_GAP: f32 = 5.0;
const MONTH_GAP: f32 = 18.0;
/// The day's number over the list, and the height of that line.
const DATE_SIZE: f32 = 44.0;
const DATE_H: f32 = 38.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Card,
    Row(usize),
}

/// A laid-out event row.
struct Row {
    item: usize,
    day: NaiveDate,
    r: R,
    sub: String,
    over: bool,
}

/// A day label of the 2x3 and 4x3 lists.
struct DayHead {
    y: f32,
    label: String,
}

/// The mini month of the 4x3 size.
#[derive(Default)]
struct Month {
    r: R,
    title: String,
    names: Vec<String>,
    days: Vec<(NaiveDate, String, Option<usize>)>,
    month: u32,
}

struct Surf {
    id: Id,
    item: Placed,
    w: f32,
    h: f32,
    head: R,
    trailing: String,
    rows: Vec<Row>,
    days: Vec<DayHead>,
    month: Option<Month>,
    empty: Option<(widget::EmptyBox, &'static str)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    db: Db,
    text: Text,
    items: Vec<Item>,
    ok: bool,
    today: NaiveDate,
    ws: usize,
    surfs: Vec<Surf>,
    next_refresh: Instant,
    /// The next reminder (a UTC timestamp), and the last one the app was started for.
    fire: Option<i64>,
    kicked: Option<i64>,
}

/// "Today", "Tomorrow", then the weekday and the day this week, the short
/// date beyond (LiteAura's `dayLabel` of the widget).
fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    match model::days_between(today, day) {
        0 => i18n::t("plugin.calendar.toolbar.today").to_string(),
        1 => i18n::t("plugin.calendar.widget.tomorrow").to_string(),
        d if d < 7 => format!("{} {}", model::weekday_name(model::weekday0(day)), day.day()),
        _ => model::day_label(day, false),
    }
}

/// The time shown for an occurrence on `day` (LiteAura's `timeText`); `range`
/// adds the end.
fn time_text(it: &Item, day: NaiveDate, range: bool) -> String {
    let all_day = || i18n::t("plugin.calendar.event.allDay").to_string();
    if it.all_day || it.start_time.is_empty() || (day != it.date && day != it.end_date) {
        return all_day();
    }
    if it.date != it.end_date {
        return if day == it.date { format!("{} →", it.start_time) } else { format!("→ {}", it.end_time) };
    }
    if range && !it.end_time.is_empty() {
        format!("{}–{}", it.start_time, it.end_time)
    } else {
        it.start_time.clone()
    }
}

/// Whether a timed occurrence today is over.
fn is_over(it: &Item, day: NaiveDate, today: NaiveDate, now_min: i32) -> bool {
    if day != today || it.all_day || it.start_time.is_empty() || it.end_date > day {
        return false;
    }
    let end = model::minutes_of(&it.end_time).unwrap_or(model::minutes_of(&it.start_time).unwrap_or(0) + 60);
    end <= now_min
}

/// Which rows stay when only `room` px fit: rows over today go first, then the
/// latest. `rows` are (height, over); returns what stays and how many of the
/// rest were cut from the end. At least one row stays.
fn fit(rows: &[(f32, bool)], gap: f32, room: f32) -> (Vec<bool>, usize) {
    let mut keep = vec![true; rows.len()];
    let used = |keep: &[bool]| {
        let n = keep.iter().filter(|k| **k).count();
        rows.iter().zip(keep).filter(|(_, k)| **k).map(|(r, _)| r.0).sum::<f32>() + gap * n.saturating_sub(1) as f32
    };
    for i in 0..rows.len() {
        if used(&keep) <= room || keep.iter().filter(|k| **k).count() < 2 {
            break;
        }
        if rows[i].1 {
            keep[i] = false;
        }
    }
    let mut hidden = 0;
    for i in (0..rows.len()).rev() {
        if used(&keep) <= room || keep.iter().filter(|k| **k).count() < 2 {
            break;
        }
        if keep[i] {
            keep[i] = false;
            hidden += 1;
        }
    }
    (keep, hidden)
}

impl Widgets {
    fn load(&mut self) {
        self.today = Local::now().date_naive();
        let grid = model::month_grid(self.today.year(), self.today.month(), self.ws);
        let from = grid.first().copied().unwrap_or(self.today).min(self.today);
        let to = grid.last().copied().unwrap_or(self.today).max(model::add_days(self.today, AHEAD_DAYS - 1));
        let cals = store::list_calendars(&self.db, USER);
        let q = RangeQuery { from: model::iso(from), to: model::iso(to), limit: 500, ..Default::default() };
        match (cals, store::occurrences(&self.db, USER, &q)) {
            (Ok(cals), Ok(occ)) => {
                self.items = occ.iter().filter_map(|o| Item::from_occurrence(o, &cals)).collect();
                self.items.sort_by(model::cmp_items);
                self.ok = true;
            }
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("{APP}: {e}");
                self.ok = false;
            }
        }
        self.fire = reminders::next_fire(&self.db, chrono::Utc::now().timestamp(), 35).ok().flatten();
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
                    head: (0.0, 0.0, 0.0, 0.0),
                    trailing: String::new(),
                    rows: Vec::new(),
                    days: Vec::new(),
                    month: None,
                    empty: None,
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

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn layout(&mut self, i: usize) {
        let today = self.today;
        let now = Local::now();
        let now_min = (now.hour() * 60 + now.minute()) as i32;
        let text = &self.text;
        let items = &self.items;
        let s = &mut self.surfs[i];
        s.rows.clear();
        s.days.clear();
        s.month = None;
        s.empty = None;
        if s.w <= 0.0 {
            return;
        }
        let (w4, h3) = (s.item.w >= 4, s.item.h >= 3);
        let f = lw::FRAME as f32;
        let card = (f, f, s.w - 2.0 * f, s.h - 2.0 * f);
        let b = widget::body(card);
        let mut side = b;
        if w4 {
            let mw = (b.2 * 0.46).round();
            side = (b.0 + mw + MONTH_GAP, b.1, b.2 - mw - MONTH_GAP, b.3);
            let mut m = Month { r: (b.0, b.1, mw, b.3), month: today.month(), ..Default::default() };
            m.title = format!("{} {}", model::month_name(today.month()), today.year());
            m.names = model::weekday_order(self.ws).iter().map(|&d| model::weekday_name(d).chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()).collect();
            let mut on = Vec::new();
            for d in model::month_grid(today.year(), today.month(), self.ws) {
                model::items_on(items, d, &mut on);
                m.days.push((d, d.day().to_string(), on.first().copied()));
            }
            s.month = Some(m);
        }
        let to = model::add_days(today, if h3 { AHEAD_DAYS - 1 } else { 1 });
        let groups = model::agenda_days(items, today, to);
        let today_n = groups.iter().find(|g| g.0 == today).map_or(0, |g| g.1.len());
        s.trailing = if today_n > 0 { today_n.to_string() } else { String::new() };
        // Beside the month grid, which marks the day, the list needs no date of its own.
        s.head = (side.0, side.1, side.2, if w4 { 0.0 } else { DATE_H });
        let top = if w4 { side.1 } else { side.1 + DATE_H + widget::GAP };
        let area = (side.0, top, side.2, (side.1 + side.3 - top).max(0.0));
        if !self.ok || groups.is_empty() {
            let msg = if !self.ok {
                "plugin.calendar.widget.unavailable"
            } else if h3 {
                "plugin.calendar.widget.nothingSoon"
            } else {
                "plugin.calendar.widget.nothingToday"
            };
            s.empty = Some((widget::empty_layout(text, area, None), msg));
            return;
        }
        // Every candidate row, then the ones that fit.
        let mut cand: Vec<(usize, NaiveDate, bool)> = Vec::new();
        for (day, list) in &groups {
            // A small card has tomorrow's first ones when today leaves them the room.
            let most = if h3 || *day == today { usize::MAX } else { 2usize.saturating_sub(today_n) };
            for &k in list.iter().take(most) {
                cand.push((k, *day, is_over(&items[k], *day, today, now_min)));
            }
        }
        // A group's label goes with its first row.
        let heights: Vec<(f32, bool)> = cand
            .iter()
            .enumerate()
            .map(|(n, (_, day, over))| {
                let first = (h3 || *day != today) && (n == 0 || cand[n - 1].1 != *day);
                (ROW_H + if first { DAY_LABEL_H + GROUP_GAP + if n > 0 { 4.0 } else { 0.0 } } else { 0.0 }, *over)
            })
            .collect();
        let (keep, hidden) = fit(&heights, ROW_GAP, area.3);
        if hidden > 0 {
            s.trailing = format!("+{hidden}");
        }
        let mut y = area.1;
        let mut last_day = None;
        let mut first = true;
        for (n, (k, day, over)) in cand.iter().enumerate() {
            if !keep[n] {
                continue;
            }
            if (h3 || *day != today) && last_day != Some(*day) {
                if !first {
                    y += 4.0;
                }
                s.days.push(DayHead { y, label: day_label(*day, today) });
                y += DAY_LABEL_H + GROUP_GAP;
                last_day = Some(*day);
            }
            first = false;
            let it = &items[*k];
            let when = time_text(it, *day, w4);
            let sub = if it.location.is_empty() { when } else { format!("{when} · {}", it.location) };
            s.rows.push(Row { item: *k, day: *day, r: (area.0, y, area.2, ROW_H), sub, over: *over });
            y += ROW_H + ROW_GAP;
        }
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        let s = &self.surfs[i];
        s.rows.iter().position(|r| inside(r.r, x, y)).map(Hit::Row).or_else(|| {
            let f = lw::FRAME as f32;
            inside((f, f, s.w - 2.0 * f, s.h - 2.0 * f), x, y).then_some(Hit::Card)
        })
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let s = &self.surfs[i];
        if s.w <= 0.0 {
            return;
        }
        // The card has the color of the calendar the next event is in.
        let next = s.rows.iter().find(|r| !r.over).and_then(|r| self.items.get(r.item));
        widget::character(next.map_or(widget::Hue::Red, |it| it.color.into()));
        lw::paint_card(cv, s.w, s.h);
        let th = theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let text = &mut self.text;
        let tint = widget::tint();
        if s.month.is_none() {
            // The day as on a tear-off calendar: its number large, its name beside it.
            let h = s.head;
            let x = text.draw(cv, &self.today.day().to_string(), h.0 - 1.0, (h.1 + DATE_SIZE * 0.8).round(), DATE_SIZE, Weight::Medium, tint) + 11.0;
            let mut right = h.0 + h.2;
            if !s.trailing.is_empty() {
                right = text.draw_right(cv, &s.trailing, right, h.1 + 15.0, 13.0, Weight::Medium, muted) - 8.0;
            }
            text.draw_fit(cv, model::weekday_name(model::weekday0(self.today)), x, h.1 + 15.0, 14.5, Weight::Medium, fg, right - x);
            text.draw_fit(cv, model::month_name(self.today.month()), x, h.1 + 33.0, 13.0, Weight::Regular, muted, h.0 + h.2 - x);
        }
        if let Some(m) = &s.month {
            if !s.trailing.is_empty() {
                text.draw_right(cv, &s.trailing, s.head.0 + s.head.2, s.head.1 + 12.0, 12.5, Weight::Medium, muted);
            }
            text.draw_fit(cv, &m.title, m.r.0, m.r.1 + 14.0, 17.0, Weight::Medium, fg, m.r.2);
            let gy = m.r.1 + 26.0;
            let rows = (m.days.len() / 7).max(1) + 1;
            let cw = m.r.2 / 7.0;
            let rh = ((m.r.1 + m.r.3 - gy) / rows as f32).max(16.0);
            let d = rh.min(cw).min(24.0);
            for (k, n) in m.names.iter().enumerate() {
                text.draw_center(cv, n, m.r.0 + cw * (k as f32 + 0.5), (gy + rh / 2.0 + 4.0).round(), 10.5, Weight::Medium, muted);
            }
            let accent = tint;
            let on_accent = widget::on(tint);
            for (k, (date, num, first)) in m.days.iter().enumerate() {
                let cx = m.r.0 + cw * ((k % 7) as f32 + 0.5);
                let cy = gy + rh * ((k / 7) as f32 + 1.5);
                let today = *date == self.today;
                if today {
                    fill_circle(cv, cx, cy, d / 2.0, accent);
                }
                let col = if today {
                    on_accent
                } else if date.month() != m.month {
                    fade(fg, 0.35)
                } else {
                    fg
                };
                text.draw_center(cv, num, cx, (cy + 4.0).round(), 12.0, if today { Weight::Medium } else { Weight::Regular }, col);
                if let Some(it) = first.and_then(|f| self.items.get(f)) {
                    fill_circle(cv, cx, cy + d / 2.0 - 2.0, 2.0, if today { on_accent } else { it.color });
                }
            }
        }
        if let Some((e, msg)) = &s.empty {
            widget::empty(cv, text, e, icons::calendar, i18n::t(msg), None, false);
            return;
        }
        for d in &s.days {
            text.draw_fit(cv, &d.label, s.head.0, (d.y + 12.0).round(), 12.5, Weight::Medium, muted, s.head.2);
        }
        for (n, row) in s.rows.iter().enumerate() {
            let Some(it) = self.items.get(row.item) else { continue };
            let r = row.r;
            let k = if row.over { 0.5 } else { 1.0 };
            // The event lies on its calendar's color.
            let on = s.hover == Some(Hit::Row(n));
            fill_rrect(cv, r.0, r.1, r.2, r.3, 9.0, fade(it.color, if on { 0.26 } else { 0.15 } * k));
            fill_rrect(cv, r.0 + 5.0, r.1 + 6.0, 3.5, r.3 - 12.0, 1.75, fade(it.color, k));
            let title = if it.title.is_empty() { i18n::t("plugin.calendar.widget.untitled") } else { it.title.as_str() };
            let mid = r.1 + r.3 / 2.0;
            text.draw_fit(cv, title, r.0 + 15.0, (mid - 2.5).round(), 13.5, Weight::Medium, fade(fg, k), r.2 - 21.0);
            text.draw_fit(cv, &row.sub, r.0 + 15.0, (mid + 13.0).round(), 12.0, Weight::Regular, fade(mix(muted, fg, 0.4), k), r.2 - 21.0);
        }
    }

    /// The next reminder is due: the app shows it (started when not running).
    fn kick(&mut self) {
        let now = chrono::Utc::now().timestamp();
        if let Some(t) = self.fire.filter(|t| *t <= now && Some(*t) != self.kicked) {
            self.kicked = Some(t);
            lite_core::bus::send_or_start(APP, "remind");
            self.fire = reminders::next_fire(&self.db, now, 35).ok().flatten();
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
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            let s = &mut self.surfs[i];
            if (s.w, s.h) != (w as f32, h as f32) {
                s.w = w as f32;
                s.h = h as f32;
                self.layout(i);
            }
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(i, x, y).filter(|h| *h != Hit::Card);
                if h != self.surfs[i].hover {
                    self.surfs[i].hover = h;
                    cx.mark(id);
                }
            }
            Pointer::Leave => {
                if self.surfs[i].hover.take().is_some() {
                    cx.mark(id);
                }
            }
            Pointer::Release { button: BTN_LEFT, x, y } => match self.hit_at(i, x, y) {
                Some(Hit::Row(n)) => {
                    let row = &self.surfs[i].rows[n];
                    let it = &self.items[row.item];
                    lw::open_app(APP, Some(&format!("open {} {}", it.event_id, model::iso(row.day))));
                }
                Some(Hit::Card) => lw::open_app(APP, None),
                None => {}
            },
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg.trim() {
            "reload" => self.sync(cx),
            "refresh" => {
                self.load();
                self.layout_all(cx);
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.kick();
        let now = Instant::now();
        if now >= self.next_refresh {
            self.next_refresh = now + REFRESH;
            self.load();
            self.layout_all(cx);
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut t = self.next_refresh.saturating_duration_since(now);
        if let Some(f) = self.fire.filter(|f| Some(*f) != self.kicked) {
            let secs = (f - chrono::Utc::now().timestamp()).max(0) as u64;
            t = t.min(Duration::from_secs(secs));
        }
        Some(t + Duration::from_millis(5))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

/// Runs the widget process until no `today` widget is placed.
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
            items: Vec::new(),
            ok: false,
            today: Local::now().date_naive(),
            ws: model::week_start(),
            surfs: Vec::new(),
            next_refresh: Instant::now() + REFRESH,
            fire: None,
            kicked: None,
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
    fn fit_drops_what_is_over_then_the_latest() {
        // Four rows of 36 with gaps of 6 need 162; 100 holds two.
        let rows = [(36.0, true), (36.0, false), (36.0, false), (36.0, false)];
        let (keep, hidden) = fit(&rows, 6.0, 100.0);
        assert_eq!(keep, [false, true, true, false]);
        assert_eq!(hidden, 1);
        let (keep, hidden) = fit(&rows, 6.0, 500.0);
        assert!(keep.iter().all(|k| *k));
        assert_eq!(hidden, 0);
        // At least one row stays.
        let (keep, _) = fit(&rows, 6.0, 10.0);
        assert_eq!(keep.iter().filter(|k| **k).count(), 1);
    }

    #[test]
    fn day_labels_and_times() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        assert_eq!(day_label(today, today), i18n::t("plugin.calendar.toolbar.today"));
        let it = Item { date: today, end_date: today, start_time: "09:00".into(), end_time: "10:00".into(), ..Default::default() };
        assert_eq!(time_text(&it, today, false), "09:00");
        assert_eq!(time_text(&it, today, true), "09:00–10:00");
        assert!(is_over(&it, today, today, 10 * 60));
        assert!(!is_over(&it, today, today, 9 * 60 + 30));
    }
}
