//! The clock menu (LiteAura's `clockMenu.js`): the month as a grid with today
//! marked and a dot on days with events, the time now under the month, the
//! chosen day's events and a button to open Calendar.
//!
//! Events come from lite-calendar's own store through its MCP server
//! (`lite-calendar --mcp`, `calendar_list` for the month), asked on a thread when
//! the menu opens or the month changes: nothing runs while it is closed.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Datelike, Local, NaiveDate, Timelike};
use lite_core::{bus, theme};
use lite_ui::button::{button, ButtonKind};
use lite_ui::hudmenu;
use lite_ui::keys::{code, Key};
use lite_ui::{i18n, widgets, Canvas, Text, Weight, R};
use serde_json::Value;

use crate::menu::{ping, Menu, Out, Paint};
use crate::weather::WEEKDAY_KEYS;

const MONTH_KEYS: [&str; 12] = [
    "plugin.calendar.month.january",
    "plugin.calendar.month.february",
    "plugin.calendar.month.march",
    "plugin.calendar.month.april",
    "plugin.calendar.month.may",
    "plugin.calendar.month.june",
    "plugin.calendar.month.july",
    "plugin.calendar.month.august",
    "plugin.calendar.month.september",
    "plugin.calendar.month.october",
    "plugin.calendar.month.november",
    "plugin.calendar.month.december",
];

const PREV: u32 = 1;
const NEXT: u32 = 2;
const OPEN: u32 = 3;
const DAY: u32 = 100;

const HEAD_H: f32 = 34.0;
const TIME_H: f32 = 22.0;
/// The next alarm's line, when there is one.
const ALARM_H: f32 = 20.0;
const WEEKDAYS_H: f32 = 18.0;
const CELL_H: f32 = 30.0;
const EVENT_H: f32 = 19.0;
/// The events' time column ("09:30–10:00").
const TIME_W: f32 = 80.0;
const ACTIONS_H: f32 = 41.0;
/// Events listed for a day; more end in "…".
const MAX_EVENTS: usize = 6;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Event {
    pub title: String,
    pub start_time: String,
    pub end_time: String,
    pub all_day: bool,
}

/// The time column (LiteAura's `formatEventTime`).
fn event_time(e: &Event) -> String {
    if e.all_day {
        i18n::t("clock.allDay").to_string()
    } else if !e.start_time.is_empty() && !e.end_time.is_empty() {
        format!("{}–{}", e.start_time, e.end_time)
    } else if !e.start_time.is_empty() {
        e.start_time.clone()
    } else {
        "—".into()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Month {
    Loading,
    /// lite-calendar is not installed.
    Missing,
    Error,
    /// Events by ISO day, each list by time then title.
    Ready(BTreeMap<String, Vec<Event>>),
}

/// Groups `calendar_list` events by day; one spanning days is listed on each.
pub fn group(events: &[Value]) -> BTreeMap<String, Vec<Event>> {
    let mut map: BTreeMap<String, Vec<Event>> = BTreeMap::new();
    for v in events {
        let Some(start) = v["date"].as_str().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()) else { continue };
        let end = v["end_date"].as_str().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()).filter(|e| *e >= start).unwrap_or(start);
        let ev = Event {
            title: v["title"].as_str().unwrap_or("").to_string(),
            start_time: v["start_time"].as_str().unwrap_or("").to_string(),
            end_time: v["end_time"].as_str().unwrap_or("").to_string(),
            all_day: v["all_day"].as_bool().unwrap_or(false),
        };
        let mut d = start;
        for _ in 0..62 {
            map.entry(d.format("%Y-%m-%d").to_string()).or_default().push(ev.clone());
            if d >= end {
                break;
            }
            d = d.succ_opt().unwrap_or(d);
        }
    }
    for list in map.values_mut() {
        list.sort_by(|a, b| a.start_time.cmp(&b.start_time).then_with(|| a.title.cmp(&b.title)));
    }
    map
}

/// The grid's cells: `None` pads before the first and after the last day.
pub fn cells(year: i32, month: u32, week_start: u32) -> Vec<Option<u32>> {
    let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) else { return Vec::new() };
    let offset = (first.weekday().num_days_from_sunday() + 7 - week_start) % 7;
    let mut out: Vec<Option<u32>> = vec![None; offset as usize];
    out.extend((1..=days_in(year, month)).map(Some));
    while !out.len().is_multiple_of(7) {
        out.push(None);
    }
    out
}

pub fn days_in(year: i32, month: u32) -> u32 {
    let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    NaiveDate::from_ymd_opt(ny, nm, 1).and_then(|d| d.pred_opt()).map(|d| d.day()).unwrap_or(30)
}

/// 0 Sunday, 1 Monday: lite-calendar's rule (US, Canada, Brazil and plain
/// English start on Sunday).
pub fn week_start_for(locale: &str) -> u32 {
    let tag = locale.split('.').next().unwrap_or("").to_ascii_lowercase().replace('-', "_");
    if tag == "en" || tag.starts_with("en_us") || tag.starts_with("en_ca") || tag == "pt_br" {
        0
    } else {
        1
    }
}

fn week_start() -> u32 {
    let lang = ["LITE_LANG", "LC_ALL", "LC_TIME", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty() && s != "C" && s != "POSIX"));
    week_start_for(lang.as_deref().unwrap_or("en"))
}

fn has_calendar() -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("lite-calendar").is_file()))
}

/// Asks lite-calendar for the month `key` ("YYYY-MM").
fn load_month(key: &str) -> Month {
    if !has_calendar() {
        return Month::Missing;
    }
    let argv = ["lite-calendar".to_string(), "--mcp".to_string()];
    let Ok(mut c) = lite_mcp::Client::spawn(&argv, Duration::from_secs(10)) else { return Month::Error };
    let r = c.call("calendar_list", serde_json::json!({ "month": key, "limit": 1000 }), Duration::from_secs(10));
    c.shutdown(Duration::from_millis(500));
    match r {
        Ok(r) if !r.is_error => {
            let text = r.text();
            let v = r.structured.or_else(|| serde_json::from_str(&text).ok()).unwrap_or(Value::Null);
            Month::Ready(group(v["events"].as_array().map(|a| a.as_slice()).unwrap_or(&[])))
        }
        _ => Month::Error,
    }
}

pub struct CalendarMenu {
    year: i32,
    month: u32,
    selected: Option<NaiveDate>,
    state: Arc<Mutex<(String, Month)>>,
    zones: Vec<(R, u32)>,
    week_start: u32,
    zone: Option<String>,
    alarm: Option<String>,
}

/// "Next alarm · Tomorrow 07:30 · Work".
fn alarm_line(at: chrono::DateTime<Local>, label: &str, today: NaiveDate) -> String {
    let time = format!("{:02}:{:02}", at.hour(), at.minute());
    let day = match (at.date_naive() - today).num_days() {
        0 => String::new(),
        1 => format!("{} ", i18n::t("clock.tomorrow")),
        _ => format!("{} ", i18n::t(WEEKDAY_KEYS[at.weekday().num_days_from_sunday() as usize])),
    };
    let mut s = format!("{} · {day}{time}", i18n::t("clock.nextAlarm"));
    if !label.is_empty() {
        s.push_str(" · ");
        s.push_str(label);
    }
    s
}

impl CalendarMenu {
    pub fn new() -> CalendarMenu {
        let today = Local::now().date_naive();
        CalendarMenu {
            year: today.year(),
            month: today.month(),
            selected: Some(today),
            state: Arc::new(Mutex::new((String::new(), Month::Loading))),
            zones: Vec::new(),
            week_start: week_start(),
            zone: None,
            alarm: None,
        }
    }

    fn month_key(&self) -> String {
        format!("{:04}-{:02}", self.year, self.month)
    }

    fn month_state(&self) -> Month {
        match self.state.lock() {
            Ok(g) if g.0 == self.month_key() => g.1.clone(),
            _ => Month::Loading,
        }
    }

    fn load(&mut self) {
        let key = self.month_key();
        if let Ok(mut g) = self.state.lock() {
            *g = (key.clone(), Month::Loading);
        }
        let state = self.state.clone();
        std::thread::spawn(move || {
            let m = load_month(&key);
            if let Ok(mut g) = state.lock() {
                // A later month may have been asked meanwhile.
                if g.0 == key {
                    g.1 = m;
                }
            }
            ping("calendar");
        });
    }

    fn step(&mut self, delta: i32) {
        let m = self.year * 12 + self.month as i32 - 1 + delta;
        self.year = m.div_euclid(12);
        self.month = m.rem_euclid(12) as u32 + 1;
        self.selected = None;
        self.load();
    }

    fn rows(&self) -> usize {
        cells(self.year, self.month, self.week_start).len() / 7
    }

    fn detail_h(&self) -> f32 {
        let lines = match self.month_state() {
            Month::Ready(map) => {
                let n = self.selected.and_then(|d| map.get(&d.format("%Y-%m-%d").to_string())).map(|l| l.len()).unwrap_or(0);
                if n == 0 {
                    1.0
                } else {
                    n.min(MAX_EVENTS + 1) as f32
                }
            }
            Month::Missing => 2.0,
            _ => 1.0,
        };
        8.0 + 18.0 + lines * EVENT_H + 6.0
    }
}

impl Menu for CalendarMenu {
    fn width(&self) -> f32 {
        hudmenu::WIDTH
    }

    fn right_aligned(&self) -> bool {
        false
    }

    fn height(&mut self, _text: &Text, max: f32) -> f32 {
        let grid = self.rows() as f32 * (CELL_H + 1.0) + 6.0;
        let alarm = if self.alarm.is_some() { ALARM_H } else { 0.0 };
        (HEAD_H + TIME_H + alarm + WEEKDAYS_H + grid + self.detail_h() + ACTIONS_H).min(max)
    }

    fn paint(&mut self, cv: &mut Canvas, p: &mut Paint, r: R) {
        self.zones.clear();
        hudmenu::popup(cv, r, theme::c("panel.card"));
        let (fg, dim, accent) = (theme::fg(), theme::dim(), theme::accent());
        let now = Local::now();
        let today = now.date_naive();
        let mut y = r.1;

        // The month between its arrows.
        let prev = (r.0 + 8.0, y + 6.0, 28.0, 28.0);
        let next = (r.0 + r.2 - 36.0, y + 6.0, 28.0, 28.0);
        hudmenu::icon_button(cv, prev, "ui/chevron-left", (p.hover)(PREV), false);
        hudmenu::icon_button(cv, next, "ui/chevron-right", (p.hover)(NEXT), false);
        self.zones.push((prev, PREV));
        self.zones.push((next, NEXT));
        let month = i18n::tf("lite.quick.monthYear", &[("month", i18n::t(MONTH_KEYS[(self.month - 1) as usize])), ("year", &self.year.to_string())]);
        p.text.draw_center(cv, &month, r.0 + r.2 / 2.0, y + 25.0, 12.5, Weight::Medium, fg);
        y += HEAD_H;

        // The time now, and the zone.
        let time = format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second());
        let line = match &self.zone {
            Some(z) => format!("{time} · {z}"),
            None => time,
        };
        p.text.draw_center(cv, &line, r.0 + r.2 / 2.0, y + 11.0, 10.5, Weight::Mono, dim);
        y += TIME_H;
        if let Some(a) = &self.alarm {
            let a = p.text.fit(a, 11.0, Weight::Regular, r.2 - 24.0);
            p.text.draw_center(cv, &a, r.0 + r.2 / 2.0, y + 9.0, 11.0, Weight::Regular, fg);
            y += ALARM_H;
        }

        // Weekday names.
        let (gx, gw) = (r.0 + 8.0, r.2 - 16.0);
        let cw = gw / 7.0;
        for i in 0..7 {
            let name = i18n::t(WEEKDAY_KEYS[(i + self.week_start as usize) % 7]).to_uppercase();
            p.text.draw_center(cv, &name, gx + cw * (i as f32 + 0.5), y + 12.0, 9.5, Weight::Medium, dim);
        }
        y += WEEKDAYS_H;

        // The days.
        let state = self.month_state();
        let events = match &state {
            Month::Ready(m) => Some(m),
            _ => None,
        };
        for (i, c) in cells(self.year, self.month, self.week_start).into_iter().enumerate() {
            let Some(day) = c else { continue };
            let Some(date) = NaiveDate::from_ymd_opt(self.year, self.month, day) else { continue };
            let cell = (gx + cw * (i % 7) as f32, y + (i / 7) as f32 * (CELL_H + 1.0), cw - 1.0, CELL_H);
            let id = DAY + day;
            if self.selected == Some(date) {
                lite_ui::canvas::fill_rrect(cv, cell.0, cell.1, cell.2, cell.3, 8.0, lite_ui::color::fade(fg, 0.10));
            }
            widgets::highlight(cv, cell, 8.0, 0.08, (p.hover)(id));
            let is_today = date == today;
            let (ink, weight) = if is_today { (accent, Weight::Medium) } else { (fg, Weight::Regular) };
            p.text.draw_center(cv, &day.to_string(), cell.0 + cell.2 / 2.0, cell.1 + 19.0, 11.5, weight, ink);
            if events.is_some_and(|m| m.contains_key(&date.format("%Y-%m-%d").to_string())) {
                lite_ui::canvas::fill_rrect(cv, cell.0 + cell.2 / 2.0 - 2.0, cell.1 + cell.3 - 6.0, 4.0, 4.0, 2.0, accent);
            }
            self.zones.push((cell, id));
        }
        y += self.rows() as f32 * (CELL_H + 1.0) + 6.0;

        // The chosen day.
        hudmenu::hairline(cv, r.0, y, r.2);
        let (dx, dw) = (r.0 + 10.0, r.2 - 20.0);
        let mut ey = y + 8.0;
        if let Some(d) = self.selected {
            let head = format!("{} {} {}", i18n::t(WEEKDAY_KEYS[d.weekday().num_days_from_sunday() as usize]), d.day(), i18n::t(MONTH_KEYS[d.month0() as usize]));
            p.text.draw_fit(cv, &head.to_uppercase(), dx, ey + 11.0, 10.5, Weight::Medium, dim, dw);
        }
        ey += 18.0;
        let quiet = |p: &mut Paint, cv: &mut Canvas, s: &str, y: f32| {
            p.text.draw_fit(cv, s, dx, y + 13.0, 11.5, Weight::Regular, dim, dw);
        };
        match &state {
            Month::Loading => quiet(p, cv, i18n::t("clock.loadingEvents"), ey),
            Month::Error => quiet(p, cv, i18n::t("clock.loadEventsFailed"), ey),
            Month::Missing => {
                p.text.draw_fit(cv, i18n::t("lite.quick.calendarMissing"), dx, ey + 13.0, 11.5, Weight::Medium, fg, dw);
                quiet(p, cv, i18n::t("lite.quick.calendarMissingBody"), ey + EVENT_H);
            }
            Month::Ready(map) => {
                let list = self.selected.and_then(|d| map.get(&d.format("%Y-%m-%d").to_string()));
                match list {
                    None => quiet(p, cv, i18n::t("clock.noEvents"), ey),
                    Some(list) => {
                        for (i, e) in list.iter().enumerate() {
                            let row_y = ey + i as f32 * EVENT_H;
                            if i == MAX_EVENTS {
                                quiet(p, cv, "…", row_y);
                                break;
                            }
                            p.text.draw_fit(cv, &event_time(e), dx, row_y + 13.0, 11.5, Weight::Regular, dim, TIME_W);
                            let title = if e.title.is_empty() { i18n::t("clock.untitled") } else { &e.title };
                            p.text.draw_fit(cv, title, dx + TIME_W + 8.0, row_y + 13.0, 11.5, Weight::Regular, fg, dw - TIME_W - 8.0);
                        }
                    }
                }
            }
        }

        // Open Calendar.
        let ay = r.1 + r.3 - ACTIONS_H;
        hudmenu::hairline(cv, r.0, ay, r.2);
        let label = i18n::t("clock.openCalendar");
        let bw = (p.text.width(label, 13.0, Weight::Medium) + 36.0).min(r.2 - 16.0);
        let b = (r.0 + r.2 - 8.0 - bw, ay + 6.0, bw, 28.0);
        button(cv, p.text, b, label, ButtonKind::Ghost, (p.hover)(OPEN));
        self.zones.push((b, OPEN));
    }

    fn zones(&self) -> &[(R, u32)] {
        &self.zones
    }

    fn press(&mut self, id: u32, _x: f32, _y: f32) -> Out {
        match id {
            PREV => self.step(-1),
            NEXT => self.step(1),
            OPEN => {
                bus::send_or_start("lite-calendar", "show");
                return Out::Close;
            }
            d if d > DAY => self.selected = NaiveDate::from_ymd_opt(self.year, self.month, d - DAY),
            _ => return Out::None,
        }
        Out::Repaint
    }

    fn key(&mut self, k: Key) -> Option<Out> {
        match k.code {
            code::PAGE_UP => self.step(-1),
            code::PAGE_DOWN => self.step(1),
            _ => return None,
        }
        Some(Out::Repaint)
    }

    fn open(&mut self) {
        let today = Local::now().date_naive();
        self.year = today.year();
        self.month = today.month();
        self.selected = Some(today);
        self.week_start = week_start();
        self.zone = lite_sys::weather::load().and_then(|w| w.timezone).or_else(lite_sys::weather::system_zone);
        let now = Local::now();
        self.alarm = lite_core::paths::next_alarm(now.timestamp_millis())
            .and_then(|(at, label)| Some(alarm_line(chrono::DateTime::from_timestamp_millis(at)?.with_timezone(&Local), &label, today)));
        self.load();
    }

    fn close(&mut self) {}

    fn refresh(&mut self) -> bool {
        true
    }

    fn wake_in(&self) -> Option<Duration> {
        // The seconds of the time line.
        let ms = Local::now().timestamp_subsec_millis() as u64;
        Some(Duration::from_millis(1000 - ms.min(999)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_cells() {
        // December 2026 starts on a Tuesday.
        let sun = cells(2026, 12, 0);
        assert_eq!(sun.iter().take_while(|c| c.is_none()).count(), 2);
        let mon = cells(2026, 12, 1);
        assert_eq!(mon.iter().take_while(|c| c.is_none()).count(), 1);
        assert_eq!(mon.len() % 7, 0);
        assert_eq!(mon.iter().flatten().count(), 31);
        assert_eq!(days_in(2024, 2), 29);
        assert_eq!(days_in(2026, 2), 28);
        // February 2026 starts on a Sunday: four exact weeks from Sunday.
        assert_eq!(cells(2026, 2, 0).len(), 28);
    }

    #[test]
    fn week_starts() {
        assert_eq!(week_start_for("en_US.UTF-8"), 0);
        assert_eq!(week_start_for("it_IT.UTF-8"), 1);
        assert_eq!(week_start_for("pt_BR"), 0);
        assert_eq!(week_start_for("en_GB"), 1);
    }

    #[test]
    fn groups_events_by_day() {
        let v: Vec<Value> = serde_json::from_str(
            r#"[{"title":"B","date":"2026-12-21","start_time":"10:00","end_time":"11:00"},
                {"title":"A","date":"2026-12-21","start_time":"09:00"},
                {"title":"Trip","date":"2026-12-22","end_date":"2026-12-24","all_day":true},
                {"title":"bad"}]"#,
        )
        .unwrap();
        let m = group(&v);
        assert_eq!(m["2026-12-21"].iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(m.len(), 4);
        assert!(m["2026-12-24"][0].all_day);
        assert_eq!(event_time(&m["2026-12-21"][1]), "10:00–11:00");
        assert_eq!(event_time(&m["2026-12-21"][0]), "09:00");
    }
}
