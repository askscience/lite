//! The window's pure logic, after LiteAura's `model.js`: date arithmetic, the
//! month grid, laying events out on the week and day time grid (overlap
//! columns, the all-day strip), drag snapping, reminder labels and the
//! recurrence form <-> RRULE mapping. No drawing and no database.

use chrono::{Datelike, Duration, NaiveDate};
use lite_calendar_core::store::{Calendar, Occurrence, Patch};
use lite_ui::i18n;
use lite_ui::tiny_skia::Color;

pub const DAY_MINUTES: i32 = 24 * 60;
pub const WEEKDAY_CODES: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];
/// Reminder lead times offered in the editor.
pub const REMINDER_PRESETS: [i64; 10] = [0, 5, 10, 15, 30, 60, 120, 1440, 2880, 10080];
/// Calendar colours offered in the Calendars panel (LiteAura's `PALETTE`).
pub const PALETTE: [&str; 8] = ["#3b82f6", "#ef4444", "#10b981", "#f59e0b", "#8b5cf6", "#ec4899", "#14b8a6", "#64748b"];

pub const WEEKDAY_KEYS: [&str; 7] = [
    "plugin.calendar.grid.sun",
    "plugin.calendar.grid.mon",
    "plugin.calendar.grid.tue",
    "plugin.calendar.grid.wed",
    "plugin.calendar.grid.thu",
    "plugin.calendar.grid.fri",
    "plugin.calendar.grid.sat",
];
pub const MONTH_KEYS: [&str; 12] = [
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

/// One occurrence the views show.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub event_id: String,
    /// The master's id for an occurrence of a series.
    pub series_id: String,
    pub calendar_id: String,
    pub title: String,
    pub location: String,
    pub description: String,
    pub date: NaiveDate,
    pub end_date: NaiveDate,
    pub start_time: String,
    pub end_time: String,
    pub all_day: bool,
    pub recurring: bool,
    /// An occurrence edited on its own (an override row).
    pub exception: bool,
    pub rrule: String,
    pub reminders: Vec<i64>,
    pub occurrence_date: NaiveDate,
    pub color: Color,
    pub read_only: bool,
}

impl Default for Item {
    fn default() -> Item {
        Item {
            event_id: String::new(),
            series_id: String::new(),
            calendar_id: String::new(),
            title: String::new(),
            location: String::new(),
            description: String::new(),
            date: NaiveDate::default(),
            end_date: NaiveDate::default(),
            start_time: String::new(),
            end_time: String::new(),
            all_day: false,
            recurring: false,
            exception: false,
            rrule: String::new(),
            reminders: Vec::new(),
            occurrence_date: NaiveDate::default(),
            color: Color::BLACK,
            read_only: false,
        }
    }
}

/// `#rrggbb` as a color (the accent's default when it cannot be read).
pub fn parse_color(hex: &str) -> Color {
    let h = hex.trim().trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6).unwrap_or(0x6fa8ff);
    Color::from_rgba8((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)
}

impl Item {
    pub fn from_occurrence(o: &Occurrence, cals: &[Calendar]) -> Option<Item> {
        let e = &o.event;
        let cal = cals.iter().find(|c| c.id == e.calendar_id);
        let date = parse_date(&o.date)?;
        let end_date = parse_date(&o.end_date).filter(|d| *d >= date).unwrap_or(date);
        Some(Item {
            event_id: e.id.clone(),
            series_id: if e.is_override() { e.parent_id.clone() } else { e.id.clone() },
            calendar_id: e.calendar_id.clone(),
            title: e.title.clone(),
            location: e.location.clone(),
            description: e.description.clone(),
            date,
            end_date,
            start_time: e.start_time.clone(),
            end_time: e.end_time.clone(),
            all_day: e.all_day,
            recurring: o.recurring,
            exception: e.is_override(),
            rrule: e.rrule.clone(),
            reminders: e.reminders.clone(),
            occurrence_date: parse_date(&o.occurrence_date).unwrap_or(date),
            color: parse_color(cal.map(|c| c.color.as_str()).unwrap_or("")),
            read_only: cal.is_some_and(|c| c.read_only),
        })
    }

    /// Covers `day`.
    pub fn on(&self, day: NaiveDate) -> bool {
        self.date <= day && self.end_date >= day
    }

    pub fn multi_day(&self) -> bool {
        self.end_date > self.date
    }
}

pub fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

pub fn iso(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

pub fn add_days(d: NaiveDate, n: i64) -> NaiveDate {
    d.checked_add_signed(Duration::days(n)).unwrap_or(d)
}

pub fn days_between(a: NaiveDate, b: NaiveDate) -> i64 {
    (b - a).num_days()
}

/// Weekday with Sunday 0 (LiteAura's `getDay`).
pub fn weekday0(d: NaiveDate) -> usize {
    d.weekday().num_days_from_sunday() as usize
}

/// The first day of the week: 0 Sunday, 1 Monday. LiteAura asks the locale; here
/// the region of `LC_TIME`, `LC_ALL` or `LANG` (US, Canada, Brazil and plain
/// English start on Sunday).
pub fn week_start() -> usize {
    let lang = ["LITE_LANG", "LC_ALL", "LC_TIME", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty() && s != "C" && s != "POSIX"));
    week_start_for(lang.as_deref().unwrap_or("en"))
}

pub fn week_start_for(locale: &str) -> usize {
    let tag = locale.split('.').next().unwrap_or("").to_ascii_lowercase().replace('-', "_");
    if tag == "en" || tag.starts_with("en_us") || tag.starts_with("en_ca") || tag == "pt_br" {
        0
    } else {
        1
    }
}

pub fn start_of_week(d: NaiveDate, ws: usize) -> NaiveDate {
    let back = (weekday0(d) + 7 - ws) % 7;
    add_days(d, -(back as i64))
}

/// The dates a month view shows: whole weeks around the month.
pub fn month_grid(year: i32, month: u32, ws: usize) -> Vec<NaiveDate> {
    let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) else { return Vec::new() };
    let start = start_of_week(first, ws);
    let dim = days_in_month(year, month) as i64;
    let lead = days_between(start, first);
    let weeks = (lead + dim + 6) / 7;
    (0..weeks * 7).map(|i| add_days(start, i)).collect()
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    let (y, m) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    NaiveDate::from_ymd_opt(y, m, 1).and_then(|d| d.pred_opt()).map(|d| d.day()).unwrap_or(30)
}

/// Weekday indexes (Sunday 0) for headers, starting at `ws`.
pub fn weekday_order(ws: usize) -> [usize; 7] {
    std::array::from_fn(|i| (ws + i) % 7)
}

pub fn minutes_of(hhmm: &str) -> Option<i32> {
    let (h, m) = hhmm.trim().split_once(':')?;
    let (h, m): (i32, i32) = (h.parse().ok()?, m.get(..2)?.parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 60 + m)
}

pub fn hhmm(minutes: i32) -> String {
    let m = minutes.clamp(0, DAY_MINUTES - 1);
    format!("{:02}:{:02}", m / 60, m % 60)
}

pub fn snap(m: f32, step: i32) -> i32 {
    ((m / step as f32).round() as i32) * step
}

/// Whether an item lies on the all-day strip of the time grid: all-day events,
/// and timed ones that last a day or more. Short overnight events (22:00 to
/// 01:00) are drawn on the grid, split at midnight.
pub fn is_strip_item(it: &Item) -> bool {
    if it.all_day || it.start_time.is_empty() {
        return true;
    }
    let span = days_between(it.date, it.end_date);
    if span >= 2 {
        return true;
    }
    if span == 1 {
        let s = minutes_of(&it.start_time).unwrap_or(0);
        let e = minutes_of(&it.end_time).unwrap_or(DAY_MINUTES);
        return e >= s;
    }
    false
}

/// LiteAura's order: by date, all-day first, then start time, then title.
pub fn cmp_items(a: &Item, b: &Item) -> std::cmp::Ordering {
    a.date
        .cmp(&b.date)
        .then(b.all_day.cmp(&a.all_day))
        .then(a.start_time.cmp(&b.start_time))
        .then(a.title.cmp(&b.title))
}

/// Indexes of the items covering `day`, sorted.
pub fn items_on(items: &[Item], day: NaiveDate, out: &mut Vec<usize>) {
    out.clear();
    out.extend((0..items.len()).filter(|&i| items[i].on(day)));
    out.sort_by(|&a, &b| cmp_items(&items[a], &items[b]));
}

/// One timed piece of an item on one day of the time grid, in minutes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub item: usize,
    pub day: usize,
    pub start: i32,
    pub end: i32,
    pub col: usize,
    pub cols: usize,
}

/// Timed segments per day for the time grid, clipped to the day (an overnight
/// event gives two). Default length when there is no end: one hour.
pub fn timed_segments(items: &[Item], days: &[NaiveDate]) -> Vec<Segment> {
    let mut out = Vec::new();
    for (i, it) in items.iter().enumerate() {
        if is_strip_item(it) {
            continue;
        }
        let start_min = minutes_of(&it.start_time).unwrap_or(0);
        let end_min = minutes_of(&it.end_time).unwrap_or((start_min + 60).min(DAY_MINUTES));
        for (di, &day) in days.iter().enumerate() {
            if day < it.date || day > it.end_date {
                continue;
            }
            let start = if day == it.date { start_min } else { 0 };
            let end = if day == it.end_date {
                if it.end_date == it.date {
                    end_min.max(start_min + 15)
                } else {
                    end_min
                }
            } else {
                DAY_MINUTES
            };
            if end <= start && day != it.date {
                continue;
            }
            out.push(Segment { item: i, day: di, start, end: end.max(start + 15).min(DAY_MINUTES), col: 0, cols: 1 });
        }
    }
    out
}

/// Side-by-side columns for the overlapping segments of one day: sets `col` and
/// `cols` (clusters of overlapping events share a column count).
pub fn layout_columns(segs: &mut [Segment]) {
    segs.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut first = 0;
    let mut cluster_end = -1;
    let mut col_ends: Vec<i32> = Vec::new();
    let flush = |segs: &mut [Segment], col_ends: &mut Vec<i32>| {
        col_ends.clear();
        for s in segs.iter_mut() {
            let col = match col_ends.iter().position(|&e| e <= s.start) {
                Some(c) => {
                    col_ends[c] = s.end;
                    c
                }
                None => {
                    col_ends.push(s.end);
                    col_ends.len() - 1
                }
            };
            s.col = col;
        }
        let n = col_ends.len().max(1);
        for s in segs.iter_mut() {
            s.cols = n;
        }
    };
    for i in 0..segs.len() {
        if i > first && segs[i].start >= cluster_end {
            flush(&mut segs[first..i], &mut col_ends);
            first = i;
            cluster_end = -1;
        }
        cluster_end = cluster_end.max(segs[i].end);
    }
    if first < segs.len() {
        flush(&mut segs[first..], &mut col_ends);
    }
}

/// A bar of the all-day strip over the shown days (indexes, clipped).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bar {
    pub item: usize,
    pub first: usize,
    pub last: usize,
    pub lane: usize,
}

pub fn strip_bars(items: &[Item], days: &[NaiveDate]) -> Vec<Bar> {
    let (Some(&from), Some(&to)) = (days.first(), days.last()) else { return Vec::new() };
    let n = days.len() as i64;
    let mut bars: Vec<Bar> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| is_strip_item(it) && it.date <= to && it.end_date >= from)
        .map(|(i, it)| Bar {
            item: i,
            first: days_between(from, it.date).max(0) as usize,
            last: days_between(from, it.end_date).min(n - 1) as usize,
            lane: 0,
        })
        .collect();
    bars.sort_by(|a, b| a.first.cmp(&b.first).then((b.last - b.first).cmp(&(a.last - a.first))));
    let mut lane_ends: Vec<usize> = Vec::new();
    for b in &mut bars {
        match lane_ends.iter().position(|&e| e < b.first) {
            Some(l) => {
                lane_ends[l] = b.last;
                b.lane = l;
            }
            None => {
                lane_ends.push(b.last);
                b.lane = lane_ends.len() - 1;
            }
        }
    }
    bars
}

/// Items grouped by day for the agenda (a multi-day item on each of its days
/// inside the range), days in order, each day's items sorted.
pub fn agenda_days(items: &[Item], from: NaiveDate, to: NaiveDate) -> Vec<(NaiveDate, Vec<usize>)> {
    let mut map: std::collections::BTreeMap<NaiveDate, Vec<usize>> = std::collections::BTreeMap::new();
    for (i, it) in items.iter().enumerate() {
        let mut day = it.date.max(from);
        let last = it.end_date.min(to);
        let mut guard = 0;
        while day <= last && guard < 400 {
            map.entry(day).or_default().push(i);
            day = add_days(day, 1);
            guard += 1;
        }
    }
    map.into_iter()
        .map(|(d, mut v)| {
            v.sort_by(|&a, &b| cmp_items(&items[a], &items[b]));
            (d, v)
        })
        .collect()
}

/* ── Moving and resizing ───────────────────────────────────── */

/// Dropped on another day (month view): same times, same length.
pub fn move_to_day(it: &Item, day: NaiveDate) -> Patch {
    let span = days_between(it.date, it.end_date);
    Patch { date: Some(iso(day)), end_date: Some(iso(add_days(day, span))), ..Default::default() }
}

/// Dropped at `day` + `minutes` (week and day views): same duration, may cross
/// midnight.
pub fn move_to_time(it: &Item, day: NaiveDate, minutes: f32) -> Patch {
    let start = minutes_of(&it.start_time).unwrap_or(0);
    let end_abs = days_between(it.date, it.end_date) as i32 * DAY_MINUTES + minutes_of(&it.end_time).unwrap_or(start + 60);
    let duration = (end_abs - start).max(15);
    let s = snap(minutes, 15).clamp(0, DAY_MINUTES - 15);
    let e = s + duration;
    Patch {
        date: Some(iso(day)),
        start_time: Some(hhmm(s)),
        end_date: Some(iso(add_days(day, (e / DAY_MINUTES) as i64))),
        end_time: Some(hhmm(e % DAY_MINUTES)),
        all_day: Some(false),
        ..Default::default()
    }
}

/// The bottom edge dragged to `minutes` on the last day (15 minutes at least).
pub fn resize_to(it: &Item, minutes: f32) -> Patch {
    let start = minutes_of(&it.start_time).unwrap_or(0);
    let mut end = snap(minutes, 15);
    if it.end_date == it.date {
        end = end.max(start + 15);
    }
    let end = end.clamp(15, DAY_MINUTES - 1);
    Patch { end_date: Some(iso(it.end_date)), end_time: Some(hhmm(end)), ..Default::default() }
}

/* ── Reminders ─────────────────────────────────────────────── */

/// A reminder's label key (under `plugin.calendar.reminder.`) and its count.
pub fn reminder_label(minutes: i64) -> (&'static str, i64) {
    let m = minutes.max(0);
    if m == 0 {
        ("atTime", 0)
    } else if m % 10080 == 0 {
        ("weeks", m / 10080)
    } else if m % 1440 == 0 {
        ("days", m / 1440)
    } else if m % 60 == 0 {
        ("hours", m / 60)
    } else {
        ("minutes", m)
    }
}

pub fn reminder_text(minutes: i64) -> String {
    match reminder_label(minutes) {
        ("atTime", _) => i18n::t("plugin.calendar.reminder.atTime").to_string(),
        (k, n) => i18n::tp(&format!("plugin.calendar.reminder.{k}"), n, &[]),
    }
}

/// Units of the custom reminder: minutes per unit.
pub const REMINDER_UNITS: [(&str, i64); 4] = [
    ("plugin.calendar.reminder.unitMinutes", 1),
    ("plugin.calendar.reminder.unitHours", 60),
    ("plugin.calendar.reminder.unitDays", 1440),
    ("plugin.calendar.reminder.unitWeeks", 10080),
];

pub fn reminder_minutes(value: i64, unit: usize) -> i64 {
    let f = REMINDER_UNITS.get(unit).map(|u| u.1).unwrap_or(1);
    (value.max(0) * f).min(4 * 10080)
}

/* ── Recurrence ────────────────────────────────────────────── */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freq {
    None,
    Daily,
    Weekly,
    Monthly,
    Yearly,
    Custom,
}

impl Freq {
    pub const MENU: [Freq; 6] = [Freq::None, Freq::Daily, Freq::Weekly, Freq::Monthly, Freq::Yearly, Freq::Custom];

    pub fn key(self) -> &'static str {
        match self {
            Freq::None => "plugin.calendar.repeat.none",
            Freq::Daily => "plugin.calendar.repeat.daily",
            Freq::Weekly => "plugin.calendar.repeat.weekly",
            Freq::Monthly => "plugin.calendar.repeat.monthly",
            Freq::Yearly => "plugin.calendar.repeat.yearly",
            Freq::Custom => "plugin.calendar.repeat.custom",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Freq::Weekly => "week",
            Freq::Monthly => "month",
            Freq::Yearly => "year",
            _ => "day",
        }
    }

    fn parse(s: &str) -> Freq {
        match s.to_ascii_lowercase().as_str() {
            "daily" => Freq::Daily,
            "weekly" => Freq::Weekly,
            "monthly" => Freq::Monthly,
            "yearly" => Freq::Yearly,
            _ => Freq::Custom,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ends {
    Never,
    Until,
    Count,
}

/// The recurrence part of the editor.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub freq: Freq,
    pub interval: u32,
    /// Weekday codes on (Sunday 0).
    pub byday: [bool; 7],
    /// Monthly on the weekday of the week instead of the day.
    pub month_weekday: bool,
    pub ends: Ends,
    pub until: Option<NaiveDate>,
    pub count: u32,
    /// The rule as it was (kept for "custom").
    pub raw: String,
}

fn rule_parts(rrule: &str) -> Vec<(String, String)> {
    rrule
        .split(';')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_uppercase(), v.trim().to_string()))
        .collect()
}

fn until_date(v: &str) -> Option<NaiveDate> {
    let u = v.get(..8)?;
    NaiveDate::parse_from_str(u, "%Y%m%d").ok()
}

/// The form for an RRULE and the series' first date.
pub fn form_from_rule(rrule: &str, date: NaiveDate) -> Form {
    let mut byday = [false; 7];
    byday[weekday0(date)] = true;
    let mut f = Form { freq: Freq::None, interval: 1, byday, month_weekday: false, ends: Ends::Never, until: None, count: 10, raw: String::new() };
    if rrule.trim().is_empty() {
        return f;
    }
    let parts = rule_parts(rrule);
    let get = |k: &str| parts.iter().find(|(p, _)| p == k).map(|(_, v)| v.as_str());
    f.freq = Freq::parse(get("FREQ").unwrap_or(""));
    f.interval = get("INTERVAL").and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
    if let Some(bd) = get("BYDAY") {
        let days: Vec<&str> = bd.split(',').collect();
        if f.freq == Freq::Weekly {
            f.byday = [false; 7];
            for d in &days {
                let code = &d[d.len().saturating_sub(2)..];
                if let Some(i) = WEEKDAY_CODES.iter().position(|c| *c == code) {
                    f.byday[i] = true;
                }
            }
        }
        if f.freq == Freq::Monthly && days.len() == 1 && days[0].starts_with(|c: char| c == '-' || c.is_ascii_digit()) {
            f.month_weekday = true;
        }
    }
    if let Some(u) = get("UNTIL") {
        f.ends = Ends::Until;
        f.until = until_date(u);
    } else if let Some(c) = get("COUNT") {
        f.ends = Ends::Count;
        f.count = c.parse().unwrap_or(1).max(1);
    }
    let known = ["FREQ", "INTERVAL", "BYDAY", "UNTIL", "COUNT", "WKST"];
    let extra = parts.iter().any(|(k, _)| !known.contains(&k.as_str()));
    if extra || (get("BYDAY").is_some() && f.freq != Freq::Weekly && !f.month_weekday) {
        f.freq = Freq::Custom;
    }
    f.raw = rrule.to_string();
    f
}

/// The nth weekday of a date in its month: 1..4, or -1 for the last.
pub fn nth_weekday(d: NaiveDate) -> i32 {
    if d.day() + 7 > days_in_month(d.year(), d.month()) {
        -1
    } else {
        d.day().div_ceil(7) as i32
    }
}

/// The RRULE of a form ('' when not recurring; custom keeps `raw`).
pub fn rule_from_form(f: &Form, date: NaiveDate) -> String {
    let freq = match f.freq {
        Freq::None => return String::new(),
        Freq::Custom => return f.raw.clone(),
        Freq::Daily => "DAILY",
        Freq::Weekly => "WEEKLY",
        Freq::Monthly => "MONTHLY",
        Freq::Yearly => "YEARLY",
    };
    let mut parts = vec![format!("FREQ={freq}")];
    let interval = f.interval.max(1);
    if interval > 1 {
        parts.push(format!("INTERVAL={interval}"));
    }
    match (f.ends, f.until) {
        (Ends::Until, Some(u)) => parts.push(format!("UNTIL={}", u.format("%Y%m%d"))),
        (Ends::Count, _) => parts.push(format!("COUNT={}", f.count.max(1))),
        _ => {}
    }
    if f.freq == Freq::Weekly {
        let mut days: Vec<&str> = (0..7).filter(|&i| f.byday[i]).map(|i| WEEKDAY_CODES[i]).collect();
        if days.is_empty() {
            days.push(WEEKDAY_CODES[weekday0(date)]);
        }
        parts.push(format!("BYDAY={}", days.join(",")));
    }
    if f.freq == Freq::Monthly && f.month_weekday {
        parts.push(format!("BYDAY={}{}", nth_weekday(date), WEEKDAY_CODES[weekday0(date)]));
    }
    parts.join(";")
}

/* ── Words ─────────────────────────────────────────────────── */

pub fn month_name(m: u32) -> &'static str {
    i18n::t(MONTH_KEYS[(m.clamp(1, 12) - 1) as usize])
}

pub fn weekday_name(w: usize) -> &'static str {
    i18n::t(WEEKDAY_KEYS[w % 7])
}

/// "Mon 21 December 2026" (LiteAura's `dayLabel`).
pub fn day_label(d: NaiveDate, year: bool) -> String {
    let base = format!("{} {} {}", weekday_name(weekday0(d)), d.day(), month_name(d.month()));
    if year {
        format!("{base} {}", d.year())
    } else {
        base
    }
}

/// The full names of the days, Sunday first.
const WEEKDAY_LONG: [&str; 7] = [
    "lite.calendar.weekday.sunday",
    "lite.calendar.weekday.monday",
    "lite.calendar.weekday.tuesday",
    "lite.calendar.weekday.wednesday",
    "lite.calendar.weekday.thursday",
    "lite.calendar.weekday.friday",
    "lite.calendar.weekday.saturday",
];

/// The name of a day or a month as the language writes it inside a line: many write it
/// small ("lun", "3 marzo"), which the full names of the days in the catalog tell.
pub fn mid_sentence(name: &str) -> String {
    if i18n::t(WEEKDAY_LONG[1]).starts_with(char::is_lowercase) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

/// "Saturday 26", as a heading begins.
pub fn day_name(d: NaiveDate) -> String {
    let mut letters = i18n::t(WEEKDAY_LONG[weekday0(d)]).chars();
    let first: String = letters.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    format!("{first}{} {}", letters.as_str(), d.day())
}

/// The heading over a day's events: "Today", "Tomorrow", "Saturday 26", with the month
/// and the year where they are not today's.
pub fn day_heading(d: NaiveDate, today: NaiveDate) -> String {
    match days_between(today, d) {
        0 => return i18n::t("plugin.calendar.toolbar.today").to_string(),
        1 => return i18n::t("plugin.calendar.agenda.tomorrow").to_string(),
        _ => {}
    }
    let mut out = day_name(d);
    if (d.year(), d.month()) != (today.year(), today.month()) {
        out.push_str(&format!(" {}", mid_sentence(month_name(d.month()))));
    }
    if d.year() != today.year() {
        out.push_str(&format!(" {}", d.year()));
    }
    out
}

/// What a search found, in order: of a series only the next one, or the last if all are
/// over.
pub fn found(items: Vec<Item>, today: NaiveDate) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for it in items {
        match out.iter_mut().find(|o| it.recurring && o.series_id == it.series_id) {
            Some(o) if o.end_date < today => *o = it,
            Some(_) => {}
            None => out.push(it),
        }
    }
    out.sort_by(cmp_items);
    out
}

/// The time shown for an item on `day` (LiteAura's `fmtTime`).
pub fn fmt_time(it: &Item, day: NaiveDate) -> String {
    let all_day = || i18n::t("plugin.calendar.event.allDay").to_string();
    if it.all_day || it.start_time.is_empty() {
        return all_day();
    }
    if day != it.date && day != it.end_date {
        return all_day();
    }
    if it.date != it.end_date {
        return if day == it.date { format!("{} →", it.start_time) } else { format!("→ {}", it.end_time) };
    }
    if it.end_time.is_empty() {
        it.start_time.clone()
    } else {
        format!("{}–{}", it.start_time, it.end_time)
    }
}

/// What a rule says, in words: "Every 2 weeks · Mon, Wed · until …".
pub fn recurrence_text(rrule: &str) -> String {
    if rrule.trim().is_empty() {
        return String::new();
    }
    let parts = rule_parts(rrule);
    let get = |k: &str| parts.iter().find(|(p, _)| p == k).map(|(_, v)| v.as_str());
    let freq = Freq::parse(get("FREQ").unwrap_or(""));
    if freq == Freq::Custom {
        return i18n::t("plugin.calendar.repeat.custom").to_string();
    }
    let interval: i64 = get("INTERVAL").and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
    let mut text = if interval > 1 {
        i18n::tp(&format!("plugin.calendar.repeat.every.{}", freq.unit()), interval, &[])
    } else {
        i18n::t(freq.key()).to_string()
    };
    if freq == Freq::Weekly {
        if let Some(bd) = get("BYDAY") {
            let names: Vec<&str> = bd
                .split(',')
                .filter_map(|c| WEEKDAY_CODES.iter().position(|w| *w == &c[c.len().saturating_sub(2)..]))
                .map(weekday_name)
                .collect();
            if !names.is_empty() {
                text.push_str(" · ");
                text.push_str(&names.join(", "));
            }
        }
    }
    if let Some(u) = get("UNTIL").and_then(until_date) {
        text.push_str(" · ");
        text.push_str(&i18n::tf("plugin.calendar.repeat.untilShort", &[("date", &day_label(u, true))]));
    } else if let Some(c) = get("COUNT").and_then(|c| c.parse::<i64>().ok()) {
        text.push_str(" · ");
        text.push_str(&i18n::tp("plugin.calendar.repeat.times", c, &[]));
    }
    text
}

/// A calendar's name as shown ("Personal" translated for the default one).
pub fn calendar_name(c: &Calendar) -> &str {
    if c.is_default && c.name == "Personal" {
        i18n::t("plugin.calendar.calendars.personal")
    } else {
        &c.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        parse_date(s).unwrap()
    }

    fn item(date: &str, end: &str, start: &str, stop: &str) -> Item {
        Item { date: d(date), end_date: d(end), start_time: start.into(), end_time: stop.into(), all_day: start.is_empty(), title: "x".into(), ..Default::default() }
    }

    #[test]
    fn month_grid_is_whole_weeks() {
        // December 2026 starts on a Tuesday.
        let g = month_grid(2026, 12, 1);
        assert_eq!(g[0], d("2026-11-30"));
        assert_eq!(g.len(), 35);
        let s = month_grid(2026, 12, 0);
        assert_eq!(s[0], d("2026-11-29"));
        assert_eq!(*s.last().unwrap(), d("2027-01-02"));
        assert_eq!(weekday_order(1), [1, 2, 3, 4, 5, 6, 0]);
    }

    #[test]
    fn week_start_by_region() {
        assert_eq!(week_start_for("en_US.UTF-8"), 0);
        assert_eq!(week_start_for("en_GB.UTF-8"), 1);
        assert_eq!(week_start_for("it_IT.UTF-8"), 1);
        assert_eq!(week_start_for("pt_BR"), 0);
    }

    #[test]
    fn times_parse_and_print() {
        assert_eq!(minutes_of("09:30"), Some(570));
        assert_eq!(minutes_of("9:05"), Some(545));
        assert_eq!(minutes_of("25:00"), None);
        assert_eq!(minutes_of(""), None);
        assert_eq!(hhmm(570), "09:30");
        assert_eq!(hhmm(5000), "23:59");
        assert_eq!(snap(52.0, 15), 45);
    }

    #[test]
    fn strip_and_segments() {
        let items = vec![
            item("2026-12-21", "2026-12-21", "09:00", "10:00"),
            item("2026-12-21", "2026-12-21", "09:30", "11:00"),
            item("2026-12-21", "2026-12-22", "22:00", "01:00"),
            item("2026-12-20", "2026-12-23", "", ""),
        ];
        assert!(!is_strip_item(&items[2]));
        assert!(is_strip_item(&items[3]));
        let days = [d("2026-12-21"), d("2026-12-22")];
        let mut segs = timed_segments(&items, &days);
        assert_eq!(segs.len(), 4);
        let mut day0: Vec<Segment> = segs.iter().copied().filter(|s| s.day == 0).collect();
        layout_columns(&mut day0);
        assert_eq!((day0[0].col, day0[0].cols), (0, 2));
        assert_eq!((day0[1].col, day0[1].cols), (1, 2));
        // 22:00 is after both: a cluster of its own.
        assert_eq!(day0[2].cols, 1);
        segs.retain(|s| s.day == 1);
        assert_eq!((segs[0].start, segs[0].end), (0, 60));
        let bars = strip_bars(&items, &days);
        assert_eq!(bars, vec![Bar { item: 3, first: 0, last: 1, lane: 0 }]);
    }

    #[test]
    fn agenda_puts_multi_day_items_on_each_day() {
        let items = vec![item("2026-12-20", "2026-12-23", "", ""), item("2026-12-22", "2026-12-22", "08:00", "")];
        let g = agenda_days(&items, d("2026-12-21"), d("2026-12-22"));
        assert_eq!(g.len(), 2);
        assert_eq!(g[1].1, vec![0, 1]);
    }

    #[test]
    fn moves_keep_the_length() {
        let it = item("2026-12-21", "2026-12-21", "23:00", "23:30");
        let p = move_to_time(&it, d("2026-12-22"), 23.0 * 60.0 + 50.0);
        assert_eq!(p.start_time.as_deref(), Some("23:45"));
        assert_eq!(p.end_date.as_deref(), Some("2026-12-23"));
        assert_eq!(p.end_time.as_deref(), Some("00:15"));
        let p = move_to_day(&item("2026-12-21", "2026-12-23", "", ""), d("2026-12-25"));
        assert_eq!(p.end_date.as_deref(), Some("2026-12-27"));
        let p = resize_to(&it, 23.0 * 60.0);
        assert_eq!(p.end_time.as_deref(), Some("23:15"));
    }

    #[test]
    fn reminder_labels() {
        assert_eq!(reminder_label(0), ("atTime", 0));
        assert_eq!(reminder_label(10080), ("weeks", 1));
        assert_eq!(reminder_label(2880), ("days", 2));
        assert_eq!(reminder_label(120), ("hours", 2));
        assert_eq!(reminder_label(45), ("minutes", 45));
        assert_eq!(reminder_minutes(3, 1), 180);
        assert_eq!(reminder_minutes(9, 3), 4 * 10080);
    }

    #[test]
    fn rules_round_trip() {
        let date = d("2026-12-21"); // a Monday
        let f = form_from_rule("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;UNTIL=20270630", date);
        assert_eq!(f.freq, Freq::Weekly);
        assert_eq!(f.interval, 2);
        assert!(f.byday[1] && f.byday[3] && !f.byday[0]);
        assert_eq!(f.until, Some(d("2027-06-30")));
        assert_eq!(rule_from_form(&f, date), "FREQ=WEEKLY;INTERVAL=2;UNTIL=20270630;BYDAY=MO,WE");
        let m = form_from_rule("FREQ=MONTHLY;BYDAY=-1MO", date);
        assert!(m.month_weekday);
        assert_eq!(rule_from_form(&m, d("2026-12-28")), "FREQ=MONTHLY;BYDAY=-1MO");
        let c = form_from_rule("FREQ=DAILY;BYHOUR=9", date);
        assert_eq!(c.freq, Freq::Custom);
        assert_eq!(rule_from_form(&c, date), "FREQ=DAILY;BYHOUR=9");
        assert_eq!(rule_from_form(&form_from_rule("", date), date), "");
        assert_eq!(nth_weekday(d("2026-12-07")), 1);
        assert_eq!(nth_weekday(d("2026-12-31")), -1);
        let n = form_from_rule("FREQ=DAILY;COUNT=5", date);
        assert_eq!((n.ends, n.count), (Ends::Count, 5));
    }

    #[test]
    fn a_search_gives_a_series_once() {
        let d = |n| NaiveDate::from_ymd_opt(2026, 12, n).unwrap();
        let one = |id: &str, day, recurring| Item { series_id: id.into(), title: id.into(), date: d(day), end_date: d(day), recurring, ..Item::default() };
        let got = found(vec![one("a", 1, true), one("b", 2, false), one("a", 8, true), one("a", 15, true), one("c", 3, true)], d(5));
        let got: Vec<(&str, u32)> = got.iter().map(|i| (i.title.as_str(), i.date.day())).collect();
        assert_eq!(got, [("b", 2), ("c", 3), ("a", 8)]);
    }
}
