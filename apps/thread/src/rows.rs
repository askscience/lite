//! A moment as the thread draws it: its colour, its icon, its words.

use std::collections::HashMap;
use std::rc::Rc;

use chrono::{Datelike, Local, NaiveDate, TimeZone};
use lite_core::apps::{self, App};
use lite_thread_core::moment::day_of;
use lite_thread_core::{Moment, When};
use lite_ui::i18n::{t, tf, tp};
use lite_ui::thread::{Body, Row, Side};
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::color::{of_name, rgba};

/// Lite's apps: short name, colour, icon.
const APPS: [(&str, (u8, u8, u8), &str); 23] = [
    ("notes", (255, 191, 102), "apps/notes"),
    ("tasks", (111, 227, 154), "apps/tasks"),
    ("calendar", (130, 172, 255), "apps/calendar"),
    ("files", (164, 182, 216), "apps/files"),
    ("music", (139, 227, 111), "apps/music"),
    ("photos", (255, 157, 187), "apps/photos"),
    ("contacts", (255, 155, 138), "apps/contacts"),
    ("mail", (116, 211, 245), "apps/mail"),
    ("clock", (179, 164, 255), "apps/clock"),
    ("chat", (159, 198, 255), "ui/message-circle"),
    ("reader", (255, 141, 128), "apps/reader"),
    ("calculator", (255, 211, 110), "apps/calculator"),
    ("calc", (121, 223, 160), "apps/calc"),
    ("videos", (255, 158, 122), "ui/video"),
    ("browser", (118, 187, 255), "apps/browser"),
    ("feeds", (255, 178, 107), "apps/feeds"),
    ("terminal", (150, 214, 190), "apps/terminal"),
    ("word", (134, 178, 255), "apps/word"),
    ("impress", (255, 170, 130), "apps/impress"),
    ("editor", (190, 178, 255), "apps/editor"),
    ("store", (120, 220, 214), "apps/plugins"),
    ("settings", (176, 186, 208), "ui/settings"),
    // The one the phone is paired with.
    ("computer", (140, 200, 255), "ui/monitor"),
];

/// "lite-notes" and "notes" are the same app.
pub fn short(app: &str) -> &str {
    app.strip_prefix("lite-").unwrap_or(app)
}

fn known(app: &str) -> Option<&'static (&'static str, (u8, u8, u8), &'static str)> {
    APPS.iter().find(|a| a.0 == short(app))
}

pub fn color(app: &str) -> Color {
    if let Some(c) = app.strip_prefix("board:").and_then(crate::stage::color_of) {
        return c;
    }
    known(app).map_or_else(|| of_name(app, 0.8), |a| rgba(a.1 .0, a.1 .1, a.1 .2, 1.0))
}

/// The other programs' names and icons, found once each.
#[derive(Default)]
pub struct Programs {
    known: HashMap<String, Option<(String, Option<Rc<Pixmap>>)>>,
}

impl Programs {
    fn get(&mut self, app: &str, scale: f32) -> Option<&(String, Option<Rc<Pixmap>>)> {
        self.known
            .entry(app.to_string())
            .or_insert_with(|| {
                let a: App = apps::find(app, lite_ui::i18n::language()).or_else(|| apps::find(&format!("lite-{app}"), lite_ui::i18n::language()))?;
                Some((a.name.clone(), a.icon_at((26.0 * scale) as u32)))
            })
            .as_ref()
    }

    pub fn name(&mut self, app: &str) -> String {
        self.get(app, 1.0).map_or_else(|| short(app).to_string(), |a| a.0.clone())
    }

    /// The theme or the scale changed.
    pub fn forget(&mut self) {
        self.known.clear();
    }
}

pub fn clock(at: i64) -> String {
    Local.timestamp_opt(at, 0).single().map_or(String::new(), |t| t.format("%H:%M").to_string())
}

fn month(m: u32) -> &'static str {
    t(MONTHS[(m as usize).clamp(1, 12) - 1])
}

const MONTHS: [&str; 12] = ["lite.thread.month.1", "lite.thread.month.2", "lite.thread.month.3", "lite.thread.month.4", "lite.thread.month.5", "lite.thread.month.6", "lite.thread.month.7", "lite.thread.month.8", "lite.thread.month.9", "lite.thread.month.10", "lite.thread.month.11", "lite.thread.month.12"];
pub const DAYS: [&str; 7] = ["lite.thread.weekday.1", "lite.thread.weekday.2", "lite.thread.weekday.3", "lite.thread.weekday.4", "lite.thread.weekday.5", "lite.thread.weekday.6", "lite.thread.weekday.7"];

pub fn month_name(y: i32, m: u32, today: NaiveDate) -> String {
    if y == today.year() { month(m).to_string() } else { format!("{} {y}", month(m)) }
}

/// "24 December", with the year when it is another one.
pub fn date(d: NaiveDate, today: NaiveDate) -> String {
    let (day, year) = (d.day().to_string(), d.year().to_string());
    let p = [("day", day.as_str()), ("month", month(d.month())), ("year", year.as_str())];
    tf(if d.year() == today.year() || (d - today).num_days().abs() < 120 { "lite.thread.date" } else { "lite.thread.date-year" }, &p)
}

/// The day in a word: today, yesterday, Thursday, 24 December.
pub fn day(d: NaiveDate, today: NaiveDate) -> String {
    match (d - today).num_days() {
        0 => t("lite.thread.today").into(),
        -1 => t("lite.thread.yesterday").into(),
        1 => t("lite.thread.tomorrow").into(),
        n if n.abs() < 7 => t(DAYS[d.weekday().num_days_from_monday() as usize]).into(),
        _ => date(d, today),
    }
}

/// When, as short as it can be said: "14:50", "Yesterday", "Thursday".
pub fn when(m: &Moment, now: i64) -> String {
    let today = day_of(now);
    if m.at >= i64::MAX / 8 {
        return String::new();
    }
    if let Some(r) = m.id.strip_prefix("month:") {
        if let Some((y, mo)) = r.split_once('-') {
            return month_name(y.parse().unwrap_or(0), mo.parse().unwrap_or(1), today);
        }
    }
    let d = day_of(m.at);
    match (m.when, m.all_day, d == today) {
        (When::Now, ..) => t("lite.thread.now").into(),
        (_, false, true) => clock(m.at),
        (When::Next, false, _) if (d - today).num_days() < 7 => tf("lite.thread.at", &[("day", &day(d, today)), ("time", &clock(m.at))]),
        _ => day(d, today),
    }
}

/// How far from now, or the date.
pub fn far(m: &Moment, now: i64) -> String {
    let today = day_of(now);
    if m.at >= i64::MAX / 8 {
        return String::new();
    }
    let d = day_of(m.at);
    let days = (d - today).num_days();
    if m.when == When::Now || m.all_day && days == 0 {
        return date(today, today);
    }
    let (past, gap) = (m.at <= now, (m.at - now).abs());
    let key = |k: &str, n: i64| tp(&format!("lite.thread.{}.{k}", if past { "ago" } else { "in" }), n, &[]);
    match gap {
        _ if m.all_day || days.abs() > 1 => if days.abs() < 7 { date(d, today) } else { key("days", days.abs()) },
        0..60 if past => t("lite.thread.ago.now").into(),
        0..3600 => key("minutes", (gap / 60).max(1)),
        _ => key("hours", (gap + 1800) / 3600),
    }
}

/// "94 photos, Site".
pub fn group_name(m: &Moment) -> String {
    let kind = match m.app.as_str() {
        "photos" => "lite.thread.photos",
        "files" => "lite.thread.files",
        "mail" => "lite.thread.mails",
        _ => "lite.thread.things",
    };
    let n = tp(kind, m.count() as i64, &[]);
    let place = if m.title.is_empty() { &m.place } else { &m.title };
    if place.is_empty() { n } else { tf("lite.thread.of", &[("what", &n), ("place", place)]) }
}

/// The name of what `m` is.
pub fn name(m: &Moment) -> String {
    if m.id.starts_with("day:") || m.id.starts_with("month:") {
        // One or two names, a line each.
        return match m.title.split_once('\n') {
            Some((a, b)) => tf("lite.thread.and", &[("a", a), ("b", b)]),
            None if m.title.is_empty() => tp("lite.thread.things", m.count() as i64, &[]),
            None => m.title.clone(),
        };
    }
    if m.is_group() { group_name(m) } else { m.title.clone() }
}

/// The row of a moment. `pictures` are the ones ready now.
pub fn row(m: &Moment, now: i64, pictures: Vec<Rc<Pixmap>>, programs: &mut Programs, scale: f32) -> Row {
    let app = known(&m.app);
    let own_icon = if app.is_none() && !m.app.starts_with("board:") { programs.get(&m.app, scale).and_then(|a| a.1.clone()) } else { None };
    let count = m.count();
    let far = m.id.starts_with("day:") || m.id.starts_with("month:");
    let note = if far {
        tp("lite.thread.things", count as i64, &[])
    } else if m.place == "birthday" && m.app == "contacts" {
        t("lite.thread.birthday").into()
    } else if m.is_group() {
        String::new()
    } else {
        m.sub.clone()
    };
    Row {
        key: m.id.clone(),
        color: color(&m.app),
        icon: if m.app.starts_with("board:") { "ui/grid" } else { app.map_or("", |a| a.2) },
        own_icon,
        name: name(m),
        note,
        // An app that was searched for is of no time.
        time: if m.id.starts_with("app:") { String::new() } else { when(m, now) },
        side: match m.when {
            When::Past => Side::Past,
            When::Now => Side::Now,
            When::Next => Side::Next,
        },
        body: if pictures.is_empty() { Body::Plain } else { Body::Pictures(pictures) },
        // Four things are a little, two hundred are a lot.
        amount: if count < 4 { 0.0 } else { ((count as f32).ln() / 5.3).min(1.0) },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_thread_core::moment::local;

    #[test]
    fn times_in_words() {
        lite_ui::i18n::load_str(include_str!("../i18n/en.json"), None);
        let d = |m, d| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        let now = local(d(12, 29), "15:40");
        let say = |at: i64, w: When| {
            let m = Moment { at, when: w, ..Default::default() };
            (when(&m, now), far(&m, now))
        };
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(say(now - 50 * 60, When::Past), s("14:50", "50 minutes ago"));
        assert_eq!(say(local(d(12, 29), "08:40"), When::Past), s("08:40", "7 hours ago"));
        assert_eq!(say(now, When::Now), s("Now", "29 December"));
        assert_eq!(say(local(d(12, 28), "20:00"), When::Past), s("Yesterday", "20 hours ago"));
        assert_eq!(say(local(d(12, 24), "20:00"), When::Past), s("Thursday", "24 December"));
        assert_eq!(say(local(d(12, 1), "20:00"), When::Past), s("1 December", "28 days ago"));
        assert_eq!(say(local(d(12, 30), "09:30"), When::Next), s("Tomorrow 09:30", "in 18 hours"));
        let g = Moment { app: "photos".into(), title: "Site".into(), inside: vec![Moment::default(); 94], ..Default::default() };
        assert_eq!(name(&g), "94 photos, Site");
        let day = Moment { id: "day:2026-12-24".into(), title: "Eve\nMenu".into(), ..Default::default() };
        assert_eq!(name(&day), "Eve and Menu");
    }
}
