//! The weather menu (LiteAura's `weatherMenu.js`): the temperature as the figure, the
//! conditions under it, the next hours and the next days at the place. The bar fetches
//! and caches the readings (lite-sys `weather`); this only draws the cache, and asks the
//! bar for a new one when it opens on an old one and when its button is pressed.

use std::time::{SystemTime, UNIX_EPOCH};

use lite_core::bus;
use lite_sys::weather::{self, Hour, Weather};
use lite_ui::hudmenu::{Figure, Line, Part, Round};
use lite_ui::{i18n, icon, text, theme, Canvas, Text, Weight, R};

use crate::calendar::{capital, weekday_name};
use crate::menu::{Menu, Out};

/// The round button: a new reading.
const RELOAD: u32 = 1;
/// The days, from here on.
const DAY: u32 = 10;
/// The hours, painted here.
const HOURS: u32 = 100;
const HOURS_N: usize = 6;
/// The space over them, and their height.
const HOURS_OVER: f32 = 16.0;
const HOURS_H: f32 = 70.3;
/// The days after today.
const DAYS_N: usize = 4;

pub struct WeatherMenu {
    w: Option<Weather>,
    hours: Vec<Hour>,
}

impl WeatherMenu {
    pub fn new() -> WeatherMenu {
        WeatherMenu { w: None, hours: Vec::new() }
    }
}

/// The short weekday names, Sunday first (the calendar's grid keys).
pub const WEEKDAY_KEYS: [&str; 7] = [
    "plugin.calendar.grid.sun",
    "plugin.calendar.grid.mon",
    "plugin.calendar.grid.tue",
    "plugin.calendar.grid.wed",
    "plugin.calendar.grid.thu",
    "plugin.calendar.grid.fri",
    "plugin.calendar.grid.sat",
];

/// The weekday of an ISO date, 0 = Sunday.
pub fn weekday0(date: &str) -> Option<usize> {
    let p: Vec<i64> = date.split('-').filter_map(|x| x.parse().ok()).collect();
    let [y, m, d] = p[..] else { return None };
    // Days since 1970-01-01 (a Thursday), by the civil-from-days inverse.
    let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some((days + 4).rem_euclid(7) as usize)
}

/// The translated label of a WMO code, the English table as the fallback.
pub fn code_label(code: i64) -> &'static str {
    match i18n::tn("weather.code", &code.to_string()) {
        "" => weather::label(code),
        s => s,
    }
}

/// The figure of a reading: "14°", "Partly cloudy · feels like 12°".
fn now(w: &Weather) -> Figure {
    let t = weather::temp_text(w.temp);
    let (value, unit) = match t.strip_suffix('°') {
        Some(n) => (n.to_string(), "°"),
        None => (t, ""),
    };
    let mut sub = code_label(w.code).to_string();
    if w.feels.is_some() {
        sub = format!("{sub} · {}", i18n::tf("lite.quick.feelsLike", &[("temp", &weather::temp_text(w.feels))]));
    }
    Figure { value, unit: unit.into(), sub, ..Figure::default() }
}

fn unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Menu for WeatherMenu {
    fn parts(&mut self) -> Vec<Part> {
        let button = |icon| vec![Round { id: RELOAD, icon, name: i18n::t("plugins.refresh").into(), on: false, disabled: false }];
        let Some(w) = self.w.as_ref().filter(|w| !w.daily.is_empty()) else {
            let (title, body) = if self.w.is_some() {
                ("weather.unavailable", "weather.unavailableBody")
            } else if lite_sys::link::online() {
                ("weather.waitingFix", "weather.waitingFixBody")
            } else {
                ("weather.offline", "weather.offlineBody")
            };
            let f = Figure { value: "—".into(), off: true, sub: i18n::t(title).into(), buttons: button("insights/weather-cloud"), ..Figure::default() };
            return vec![Part::Figure(f), Part::Note(i18n::t(body).into())];
        };
        let mut v = vec![Part::Figure(Figure { buttons: button(weather::icon(w.code)), ..now(w) })];
        let hours = w.next_hours(unix(), HOURS_N);
        if hours.len() == HOURS_N {
            // The first of them tells which they are, the reading what they say.
            let first: u64 = hours[0].time.bytes().filter(u8::is_ascii_digit).fold(0, |n, d| n * 10 + (d - b'0') as u64);
            self.hours = hours.to_vec();
            v.push(Part::Own { id: HOURS, h: HOURS_OVER + HOURS_H, state: first ^ (w.at << 20), zones: Vec::new() });
        }
        v.push(Part::Heading(format!("{} · Open-Meteo", i18n::t("lite.quick.nextDays")), Vec::new()));
        for (i, d) in w.daily.iter().skip(1).take(DAYS_N).enumerate() {
            let title = weekday0(&d.date).map(|w| capital(weekday_name(w))).unwrap_or_default();
            let value = format!("{} / {}", weather::temp_text(d.min), weather::temp_text(d.max));
            v.push(Part::Row(Line { id: DAY + i as u32, icon: weather::icon(d.code), title, value, ..Line::default() }));
        }
        v
    }

    fn own(&self, cv: &mut Canvas, text: &mut Text, _id: u32, r: R, _hover: &dyn Fn(u32) -> f32) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let y = r.1 + HOURS_OVER;
        let line = (HOURS_H - 34.0) / 2.0;
        let pitch = (r.2 + 4.0) / HOURS_N as f32;
        for (i, h) in self.hours.iter().enumerate() {
            let cx = r.0 + (i as f32 + 0.5) * pitch - 2.0;
            text.draw_center(cv, h.time.get(11..13).unwrap_or(""), cx, text::baseline(y, line, 12.5), 12.5, Weight::Regular, muted);
            icon::draw(cv, weather::hour_icon(h), cx, y + line + 17.0, 20.0, fg);
            text.draw_center(cv, &weather::temp_text(h.temp), cx, text::baseline(y + line + 34.0, line, 12.5), 12.5, Weight::Bold, fg);
        }
    }

    fn press(&mut self, id: u32, _at: Option<f32>) -> Out {
        if id == RELOAD {
            bus::send(bus::BAR, "weather");
        }
        Out::None
    }

    fn open(&mut self) {
        self.w = weather::load();
        if weather::stale(self.w.as_ref()) {
            // The bar owns the schedule and the fetch; it sends `refresh weather`.
            bus::send(bus::BAR, "weather");
        }
    }

    fn close(&mut self) {}

    fn refresh(&mut self) -> bool {
        self.w = weather::load();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_sys::weather::Day;

    #[test]
    fn a_reading_makes_the_menu() {
        i18n::load_str(include_str!("../i18n/en.json"), None);
        let day = |date: &str| Day { date: date.into(), code: 61, min: Some(8.0), max: Some(12.2) };
        let w = Weather {
            place: "Rome".into(),
            lat: 0.0,
            lon: 0.0,
            timezone: None,
            code: 2,
            temp: Some(14.2),
            feels: Some(12.0),
            hourly: Vec::new(),
            offset: 0,
            daily: vec![day("2026-12-23"), day("2026-12-24"), day("2026-12-25")],
            at: 0,
        };
        let f = now(&w);
        assert_eq!((f.value.as_str(), f.unit.as_str(), f.sub.as_str()), ("14", "°", "Partly cloudy · feels like 12°"));
        assert_eq!(now(&Weather { temp: None, feels: None, ..w.clone() }).value, "—");
        let mut m = WeatherMenu { w: Some(w), hours: Vec::new() };
        // Today is the figure; without hours their row is left out.
        let v = m.parts();
        assert_eq!(v.len(), 4);
        assert!(matches!(&v[2], Part::Row(l) if l.title == "Thursday" && l.value == "8° / 12°"));
        m.w = None;
        assert!(matches!(&m.parts()[..], [Part::Figure(f), Part::Note(_)] if f.off));
    }

    #[test]
    fn weekdays_from_dates() {
        assert_eq!(super::weekday0("2026-12-21"), Some(1));
        assert_eq!(super::weekday0("2026-12-27"), Some(0));
        assert_eq!(super::weekday0("2024-02-29"), Some(4));
        assert_eq!(super::weekday0("1970-01-01"), Some(4));
        assert_eq!(super::weekday0("x"), None);
    }
}
