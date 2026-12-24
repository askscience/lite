//! The clock menu (LiteAura's `clockMenu.js`): the time as the figure, the day, the zone
//! and the next alarm under it, the month as a grid with today marked and a dot on the
//! days with events, the chosen day's events and a way to Calendar.
//!
//! Events come from lite-calendar's own store through its MCP server
//! (`lite-calendar --mcp`, `calendar_list` for the month), asked on a thread when
//! the menu opens or the month changes: nothing runs while it is closed.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Datelike, Local, NaiveDate, Timelike};
use lite_core::bus;
use lite_ui::button::IconButton;
use lite_ui::canvas::fill_rrect;
use lite_ui::color::{fade, oklch};
use lite_ui::hudmenu::{Figure, Part};
use lite_ui::keys::{code, Key};
use lite_ui::{access, i18n, parts, text, theme, Canvas, Text, Weight, R};
use serde_json::Value;

use crate::menu::{ping, Menu, Out};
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
/// What it paints itself: the month, and the events of the day from [`EVENT`] on.
const MONTH: u32 = 1000;
const EVENT: u32 = 1001;

/// The month: the space over its name, the name between the arrows, the letters of the
/// days, the days and what is between them.
const OVER: f32 = 14.0;
const HEAD_H: f32 = 34.0;
const LETTERS_Y: f32 = OVER + HEAD_H + 6.0;
const LETTERS_H: f32 = 25.4;
const GAP: f32 = 4.0;
const GRID_Y: f32 = LETTERS_Y + LETTERS_H + GAP;
/// The width between a menu's insets, and a day's width and height.
const W: f32 = lite_ui::hudmenu::WIDTH - 2.0 * (lite_ui::hudmenu::PAD + lite_ui::hudmenu::INSET);
const CELL: (f32, f32) = ((W - 6.0 * GAP) / 7.0, (W - 6.0 * GAP) / 7.0 / 1.15);
/// Between two events.
const EVENT_GAP: f32 = 8.0;

#[derive(Clone, Debug, Default, PartialEq, Hash)]
pub struct Event {
    pub title: String,
    pub start_time: String,
    pub end_time: String,
    pub all_day: bool,
    pub location: String,
    /// The hue of its calendar's color, `None` when it has none.
    pub hue: Option<i32>,
}

/// When it is (LiteAura's `formatEventTime`).
fn event_time(e: &Event) -> String {
    if e.all_day {
        i18n::t("clock.allDay").to_string()
    } else if !e.start_time.is_empty() && !e.end_time.is_empty() {
        format!("{}–{}", e.start_time, e.end_time)
    } else if !e.start_time.is_empty() {
        e.start_time.clone()
    } else {
        String::new()
    }
}

/// The line under an event: when and where.
fn event_line(e: &Event) -> String {
    [event_time(e), e.location.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// The hue of "#rrggbb".
fn hue(color: &str) -> Option<i32> {
    let v = u32::from_str_radix(color.strip_prefix('#').filter(|c| c.len() == 6)?, 16).ok()?;
    let (_, chroma, h) = lite_ui::color::to_oklch(lite_ui::color::rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, 1.0));
    (chroma > 0.02).then_some(h.round() as i32)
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
            location: v["location"].as_str().unwrap_or("").trim().to_string(),
            hue: v["color"].as_str().and_then(hue),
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
    week_start: u32,
    zone: Option<String>,
    alarm: Option<String>,
    /// As last laid out: the days with events (a bit each), and those of the chosen one.
    dots: u32,
    events: Vec<Event>,
}

/// The name of a day of the week, and of a month as it stands after a day.
pub fn weekday_name(d: usize) -> &'static str {
    i18n::t("lite.quick.longDays").split(',').nth(d).unwrap_or("")
}

fn month_name(m0: u32) -> &'static str {
    i18n::t("lite.quick.longMonths").split(',').nth(m0 as usize).unwrap_or("")
}

/// "Wednesday, December 23", as the language says it.
fn long_date(d: NaiveDate) -> String {
    i18n::tf("lite.quick.longDate", &[("weekday", weekday_name(d.weekday().num_days_from_sunday() as usize)), ("day", &d.day().to_string()), ("month", month_name(d.month0()))])
}

/// With a capital first letter, for a heading.
pub fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Where day number `i` of the grid is in the month.
fn cell(i: usize) -> R {
    ((i % 7) as f32 * (CELL.0 + GAP), GRID_Y + (i / 7) as f32 * (CELL.1 + GAP), CELL.0, CELL.1)
}

/// The arrows beside the name of the month.
fn arrow(i: usize) -> R {
    (W - (2 - i) as f32 * HEAD_H, OVER, HEAD_H, HEAD_H)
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
            week_start: week_start(),
            zone: None,
            alarm: None,
            dots: 0,
            events: Vec::new(),
        }
    }

    fn month_key(&self) -> String {
        format!("{:04}-{:02}", self.year, self.month)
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

    fn cells(&self) -> Vec<Option<u32>> {
        cells(self.year, self.month, self.week_start)
    }

    /// Takes what is known of the month: the days with events and those of the chosen
    /// one. What to say instead of them, when there is something.
    fn take_events(&mut self) -> Vec<&'static str> {
        self.dots = 0;
        self.events.clear();
        let key = self.month_key();
        let Ok(g) = self.state.lock() else { return Vec::new() };
        match &g.1 {
            _ if g.0 != key => vec![i18n::t("clock.loadingEvents")],
            Month::Loading => vec![i18n::t("clock.loadingEvents")],
            Month::Error => vec![i18n::t("clock.loadEventsFailed")],
            Month::Missing => vec![i18n::t("lite.quick.calendarMissing"), i18n::t("lite.quick.calendarMissingBody")],
            Month::Ready(map) => {
                // An event that began before the month is under its own days too.
                for d in map.keys().filter_map(|k| k.strip_prefix(&key)?.strip_prefix('-')?.parse::<u32>().ok()) {
                    self.dots |= 1 << d.min(31);
                }
                let Some(day) = self.selected else { return Vec::new() };
                match map.get(&day.format("%Y-%m-%d").to_string()) {
                    Some(list) => {
                        self.events.clone_from(list);
                        Vec::new()
                    }
                    None => vec![i18n::t("clock.noEvents")],
                }
            }
        }
    }

    fn paint_month(&self, cv: &mut Canvas, text: &mut Text, r: R, hover: &dyn Fn(u32) -> f32) {
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        let at = |z: R| (r.0 + z.0, r.1 + z.1, z.2, z.3);
        for (i, (icon, id)) in [("ui/chevron-left", PREV), ("ui/chevron-right", NEXT)].into_iter().enumerate() {
            let b = at(arrow(i));
            access::add(cv, b, || access::Info::button(i18n::t(if id == PREV { "clock.prevMonth" } else { "clock.nextMonth" })));
            let _q = access::quiet(cv);
            IconButton::new(icon).size(20.0).paint(cv, b, hover(id));
        }
        let name = i18n::tf("lite.quick.monthYear", &[("month", i18n::t(MONTH_KEYS[(self.month - 1) as usize])), ("year", &self.year.to_string())]);
        text.draw_fit(cv, &capital(&name), r.0, text::baseline(r.1 + OVER, HEAD_H, 16.0), 16.0, Weight::Bold, fg, r.2 - 2.0 * HEAD_H - 8.0);
        for i in 0..7 {
            let day = i18n::t(WEEKDAY_KEYS[(i + self.week_start as usize) % 7]);
            let letter: String = day.chars().take(1).flat_map(char::to_uppercase).collect();
            let c = at(cell(i));
            text.draw_center(cv, &letter, c.0 + c.2 / 2.0, text::baseline(r.1 + LETTERS_Y, LETTERS_H, 12.0), 12.0, Weight::Regular, muted);
        }
        let today = Local::now().date_naive();
        for (i, day) in self.cells().into_iter().enumerate() {
            let Some(date) = day.and_then(|d| NaiveDate::from_ymd_opt(self.year, self.month, d)) else { continue };
            let (d, c) = (date.day(), at(cell(i)));
            let label = d.to_string();
            let chosen = self.selected == Some(date);
            access::add(cv, c, || access::Info::button(&label).on(chosen));
            let round = th.round(50.0).min(c.3 / 2.0);
            let h = hover(DAY + d);
            let is_today = date == today;
            if is_today {
                fill_rrect(cv, c.0, c.1, c.2, c.3, round, th.color("palette.key"));
            } else if chosen {
                fill_rrect(cv, c.0, c.1, c.2, c.3, round, th.color("palette.soft2"));
            } else if h > 0.004 {
                fill_rrect(cv, c.0, c.1, c.2, c.3, round, fade(th.color("palette.soft"), h));
            }
            let (ink, weight) = if is_today { (th.color("palette.on_key"), Weight::Bold) } else { (fg, Weight::Regular) };
            text.draw_center(cv, &label, c.0 + c.2 / 2.0, text::baseline(c.1, c.3, 14.0), 14.0, weight, ink);
            if self.dots & (1 << d) != 0 {
                let ink = if is_today { ink } else { accent };
                fill_rrect(cv, c.0 + c.2 / 2.0 - 2.5, c.1 + c.3 - 7.0 - 5.0, 5.0, 5.0, 2.5, ink);
            }
        }
    }
}

impl Menu for CalendarMenu {
    fn parts(&mut self) -> Vec<Part> {
        let now = Local::now();
        let today = now.date_naive();
        let mut sub = long_date(today);
        if let Some(z) = &self.zone {
            sub = format!("{sub} · {z}");
        }
        if let Some(a) = &self.alarm {
            sub = format!("{sub}\n{a}");
        }
        let mut v = vec![Part::Figure(Figure { value: format!("{:02}:{:02}", now.hour(), now.minute()), unit: format!(":{:02}", now.second()), sub, ..Figure::default() })];
        let notes = self.take_events();

        let cells = self.cells();
        let mut zones = vec![(arrow(0), PREV), (arrow(1), NEXT)];
        zones.extend(cells.iter().enumerate().filter_map(|(i, d)| Some((cell(i), DAY + (*d)?))));
        let h = GRID_Y + (cells.len() / 7) as f32 * (CELL.1 + GAP) - GAP;
        // Painted again when what it shows is another.
        let mut state = DefaultHasher::new();
        (self.year, self.month, self.selected, today, self.dots, self.week_start).hash(&mut state);
        v.push(Part::Own { id: MONTH, h, state: state.finish(), zones });

        if let Some(d) = self.selected {
            let heading = if d == today { i18n::t("weather.today").to_string() } else { capital(&long_date(d)) };
            v.push(Part::Heading(heading, Vec::new()));
        }
        v.extend(notes.into_iter().map(|n| Part::Note(n.into())));
        let last = self.events.len().saturating_sub(1);
        for (i, e) in self.events.iter().enumerate() {
            let mut state = DefaultHasher::new();
            e.hash(&mut state);
            let h = parts::EVENT_H + if i < last { EVENT_GAP } else { 0.0 };
            v.push(Part::Own { id: EVENT + i as u32, h, state: state.finish(), zones: Vec::new() });
        }
        v.push(Part::Link(OPEN, i18n::t("clock.openCalendar").into()));
        v
    }

    fn own(&self, cv: &mut Canvas, text: &mut Text, id: u32, r: R, hover: &dyn Fn(u32) -> f32) {
        if id == MONTH {
            return self.paint_month(cv, text, r, hover);
        }
        let Some(e) = self.events.get((id - EVENT) as usize) else { return };
        let color = match e.hue {
            Some(h) => oklch(0.6, 0.13, h as f32),
            None => theme::current().color("palette.accent"),
        };
        let title = if e.title.is_empty() { i18n::t("clock.untitled") } else { &e.title };
        parts::event(cv, text, (r.0, r.1, r.2, parts::EVENT_H), color, title, &event_line(e), 0.0);
    }

    fn press(&mut self, id: u32, _at: Option<f32>) -> Out {
        match id {
            PREV => self.step(-1),
            NEXT => self.step(1),
            OPEN => {
                bus::send_or_start("lite-calendar", "show");
                return Out::Close;
            }
            d if d > DAY && d < MONTH => self.selected = NaiveDate::from_ymd_opt(self.year, self.month, d - DAY),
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
        // The seconds of the figure.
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
        assert_eq!(event_line(&Event { location: "Room 4".into(), ..m["2026-12-21"][0].clone() }), "09:00 · Room 4");
        assert_eq!(event_line(&Event::default()), "");
    }

    #[test]
    fn days_are_named_as_the_language_does() {
        i18n::load_str(include_str!("../i18n/en.json"), None);
        assert_eq!(long_date(NaiveDate::from_ymd_opt(2026, 12, 23).unwrap()), "Wednesday, December 23");
        assert_eq!((capital("mercoledì"), capital("")), ("Mercoledì".to_string(), String::new()));
        // Every language has seven days and twelve months.
        for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/i18n")).unwrap() {
            let f = f.unwrap().path();
            let v: Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
            for (key, n) in [("lite.quick.longDays", 7), ("lite.quick.longMonths", 12)] {
                let names: Vec<&str> = v[key].as_str().unwrap_or("").split(',').filter(|s| !s.trim().is_empty()).collect();
                assert_eq!(names.len(), n, "{key} in {f:?}");
            }
            let line = v["lite.quick.longDate"].as_str().unwrap_or("");
            assert!(["{weekday}", "{day}", "{month}"].iter().all(|p| line.contains(p)), "{f:?}");
        }
    }

    #[test]
    fn the_month_marks_its_days_and_lists_the_chosen_one() {
        let mut m = CalendarMenu::new();
        (m.year, m.month, m.selected) = (2026, 12, NaiveDate::from_ymd_opt(2026, 12, 4));
        let e = |t: &str| Event { title: t.into(), ..Event::default() };
        let map = BTreeMap::from([("2026-12-04".to_string(), vec![e("A"), e("B")]), ("2026-11-30".to_string(), vec![e("Old")])]);
        *m.state.lock().unwrap() = ("2026-12".into(), Month::Ready(map));
        assert!(m.take_events().is_empty());
        assert_eq!((m.dots, m.events.len()), (1 << 4, 2));
        // Another day, with nothing: only the figure's seconds and the day change.
        assert!(matches!(m.press(DAY + 5, None), Out::Repaint));
        assert_eq!(m.take_events().len(), 1);
        assert!(m.events.is_empty());
        let grid = m.parts().into_iter().find_map(|p| if let Part::Own { id: MONTH, h, zones, .. } = p { Some((h, zones)) } else { None }).unwrap();
        assert_eq!(grid.1.len(), 2 + 31);
        assert!(grid.1.iter().all(|(z, _)| z.0 >= 0.0 && z.0 + z.2 <= W + 0.01 && z.1 + z.3 <= grid.0 + 0.01));
    }

    #[test]
    fn colors_give_their_hue() {
        assert_eq!(hue("#808080"), None);
        assert!((200..280).contains(&hue("#3b82f6").unwrap()));
        assert_eq!(hue("blue"), None);
    }
}
