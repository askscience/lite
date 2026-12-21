//! The weather menu (LiteAura's `weatherMenu.js`): the current conditions and
//! the next five days at the place. The bar fetches and caches the readings
//! (lite-sys `weather`); this only draws the cache, and on an open with nothing
//! cached asks the bar for a reading.

use lite_core::bus;
use lite_sys::weather::{self, Weather};
use lite_ui::hudmenu;
use lite_core::theme;
use lite_ui::{i18n, icon, Canvas, Text, Weight, R};

use crate::menu::{Menu, Out, Paint};

pub struct WeatherMenu {
    w: Option<Weather>,
}

impl WeatherMenu {
    pub fn new() -> WeatherMenu {
        WeatherMenu { w: None }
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

/// "Today", then short weekday names (LiteAura's `forecastDayLabel`).
fn day_label(date: &str, index: usize) -> String {
    if index == 0 {
        return i18n::t("weather.today").to_string();
    }
    weekday0(date).map(|w| i18n::t(WEEKDAY_KEYS[w]).to_string()).unwrap_or_default()
}

/// The translated label of a WMO code, the English table as the fallback.
pub fn code_label(code: i64) -> &'static str {
    match i18n::tn("weather.code", &code.to_string()) {
        "" => weather::label(code),
        s => s,
    }
}

const HEAD_H: f32 = 52.0;
const META_H: f32 = 22.0;
const DAY_H: f32 = 31.0;
const EMPTY_H: f32 = 56.0;

impl Menu for WeatherMenu {
    fn width(&self) -> f32 {
        hudmenu::WIDTH
    }

    fn right_aligned(&self) -> bool {
        false
    }

    fn height(&mut self, _text: &Text, max: f32) -> f32 {
        let days = self.w.as_ref().map(|w| w.daily.len()).unwrap_or(0);
        let body = if days > 0 { META_H + days as f32 * DAY_H + 6.0 } else { EMPTY_H };
        (HEAD_H + body).min(max)
    }

    fn paint(&mut self, cv: &mut Canvas, p: &mut Paint, r: R) {
        hudmenu::popup(cv, r, theme::c("panel.card"));
        let (fg, dim, accent) = (theme::fg(), theme::dim(), theme::accent());
        let x = r.0 + 12.0;
        let w = r.2 - 24.0;
        let y = r.1 + 10.0;
        let wt = self.w.clone().filter(|w| !w.daily.is_empty());
        let (code, temp, label) = match &wt {
            Some(w) => (w.code, weather::temp_text(w.temp), code_label(w.code).to_string()),
            None => (-1, "—".into(), i18n::t("weather.locating").to_string()),
        };
        let ink = if wt.is_some() { accent } else { dim };
        icon::draw(cv, if code < 0 { "insights/weather-cloud" } else { weather::icon(code) }, x + 15.0, y + 18.0, 30.0, ink);
        p.text.draw(cv, &temp, x + 40.0, y + 20.0, 21.0, Weight::Medium, fg);
        p.text.draw_fit(cv, &label, x + 40.0, y + 36.0, 11.5, Weight::Medium, dim, w - 40.0);
        let mut yy = r.1 + HEAD_H;
        let Some(wt) = wt else {
            let (title, body) = if self.w.is_some() {
                ("weather.unavailable", "weather.unavailableBody")
            } else if lite_sys::link::online() {
                ("weather.waitingFix", "weather.waitingFixBody")
            } else {
                ("weather.offline", "weather.offlineBody")
            };
            p.text.draw_fit(cv, i18n::t(title), x, yy + 18.0, 12.5, Weight::Medium, fg, w);
            p.text.draw_fit(cv, i18n::t(body), x, yy + 36.0, 11.0, Weight::Regular, dim, w);
            return;
        };
        let meta = [wt.timezone.clone().unwrap_or_default(), "Open-Meteo".to_string()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        p.text.draw_fit(cv, &meta, x, yy + 10.0, 10.0, Weight::Regular, dim, w);
        yy += META_H;
        let (dx, dw) = (r.0 + 14.0, r.2 - 28.0);
        for (i, d) in wt.daily.iter().enumerate() {
            let base = yy + 19.0;
            let right = dx + dw;
            p.text.draw_fit(cv, &day_label(&d.date, i), dx, base, 11.5, Weight::Regular, fg, dw - 110.0);
            icon::draw(cv, weather::icon(d.code), right - 66.0 - 8.0 - 9.0, yy + 15.0, 18.0, accent);
            let min_x = p.text.draw_right(cv, &weather::temp_text(d.min), right, base, 11.5, Weight::Regular, dim);
            p.text.draw_right(cv, &weather::temp_text(d.max), min_x - 6.0, base, 11.5, Weight::Medium, fg);
            yy += DAY_H;
        }
    }

    fn zones(&self) -> &[(R, u32)] {
        &[]
    }

    fn press(&mut self, _id: u32, _x: f32, _y: f32) -> Out {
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
    #[test]
    fn weekdays_from_dates() {
        assert_eq!(super::weekday0("2026-12-21"), Some(1));
        assert_eq!(super::weekday0("2026-12-27"), Some(0));
        assert_eq!(super::weekday0("2024-02-29"), Some(4));
        assert_eq!(super::weekday0("1970-01-01"), Some(4));
        assert_eq!(super::weekday0("x"), None);
    }
}
