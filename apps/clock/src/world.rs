//! The World tab: saved cities with their time, day or night, the day against
//! here and the difference from the local time; move up and remove. Cities are
//! added from the search page (`editor`).

use chrono::{Offset, Timelike, Utc};
use chrono_tz::Tz;
use lite_clock_core::cities;
use lite_clock_core::store::{self, SavedCity};
use lite_ui::app::Cx;
use lite_ui::{button, editorial, i18n, Canvas, Weight, R};

use crate::model;
use crate::{icons, up, Clock, Hit, PAD, USER};

const ROW: f32 = 64.0;

pub struct CityItem {
    pub c: SavedCity,
    pub tz: Option<Tz>,
    pub time: String,
    pub sub: String,
    pub day: bool,
    pub r: R,
    pub up_r: Option<R>,
    pub rm_r: R,
}

/// "3 h 30 min" from minutes.
fn span_label(minutes: i32) -> String {
    let (h, m) = (minutes / 60, minutes % 60);
    let hs = i18n::tf("plugin.clock.timers.hours", &[("n", &h.to_string())]);
    let ms = i18n::tf("plugin.clock.timers.minutes", &[("n", &m.to_string())]);
    match (h, m) {
        (0, _) => ms,
        (_, 0) => hs,
        _ => format!("{hs} {ms}"),
    }
}

/// "Same time", "2 h ahead", "5 h 30 min behind".
fn diff_label(minutes: i32) -> String {
    if minutes == 0 {
        return i18n::t("plugin.clock.world.same").to_string();
    }
    let span = span_label(minutes.abs());
    let key = if minutes > 0 { "plugin.clock.world.ahead" } else { "plugin.clock.world.behind" };
    i18n::tf(key, &[("span", &span)])
}

fn day_label(shift: i32) -> &'static str {
    match shift {
        s if s > 0 => i18n::t("plugin.clock.world.tomorrow"),
        s if s < 0 => i18n::t("plugin.clock.world.yesterday"),
        _ => i18n::t("plugin.clock.world.today"),
    }
}

impl Clock {
    pub fn load_cities(&mut self) {
        let list = store::list_cities(&self.db, USER).unwrap_or_else(|e| {
            eprintln!("lite-clock: {e}");
            Vec::new()
        });
        let zero = (0.0, 0.0, 0.0, 0.0);
        self.cities = list
            .into_iter()
            .map(|c| CityItem { tz: c.place.zone(), c, time: String::new(), sub: String::new(), day: true, r: zero, up_r: None, rm_r: zero })
            .collect();
    }

    /// The cities' times and lines, for this minute.
    pub fn refresh_cities(&mut self) {
        let now = Utc::now();
        let here = now.with_timezone(&chrono::Local).offset().fix().local_minus_utc();
        for item in &mut self.cities {
            let Some(tz) = item.tz else {
                item.time.clear();
                item.sub = item.c.place.country.clone();
                continue;
            };
            let local = now.with_timezone(&tz);
            model::clock_label(&mut item.time, local.hour(), local.minute());
            item.day = cities::is_day(item.c.place.lat, item.c.place.lon, now, local.hour());
            let diff = (model::zone_offset(tz, now) - here) / 60;
            let mut sub = String::new();
            if !item.c.place.country.is_empty() {
                sub.push_str(&item.c.place.country);
                sub.push_str(" · ");
            }
            sub.push_str(day_label(model::day_shift(tz, now)));
            sub.push_str(" · ");
            sub.push_str(&diff_label(diff));
            item.sub = sub;
        }
    }

    pub fn layout_world(&mut self, y: f32) -> f32 {
        if self.cities.is_empty() {
            return self.layout_empty(y, i18n::t("plugin.clock.world.emptyBody"));
        }
        let mut y = y;
        let w = self.w;
        for (i, item) in self.cities.iter_mut().enumerate() {
            item.r = (6.0, y, w - 12.0, ROW);
            let cy = y + ROW / 2.0;
            item.rm_r = (w - PAD - 4.0 - 32.0, cy - 16.0, 32.0, 32.0);
            item.up_r = (i > 0).then_some((item.rm_r.0 - 34.0, item.rm_r.1, 32.0, 32.0));
            if let Some(r) = item.up_r {
                self.hits.push((r, Hit::CityUp(i as u16), true));
            }
            self.hits.push((item.rm_r, Hit::CityRemove(i as u16), true));
            y += ROW;
        }
        y
    }

    pub fn paint_world(&mut self, cv: &mut Canvas, off: f32) {
        if self.cities.is_empty() {
            self.paint_empty(cv, off, icons::globe, i18n::t("plugin.clock.world.emptyTitle"), i18n::t("plugin.clock.world.emptyBody"));
            return;
        }
        let th = lite_ui::theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let size = if self.w < 520.0 { 19.0 } else { 24.0 };
        let n = self.cities.len();
        for (i, item) in self.cities.iter().enumerate() {
            let r = up(item.r, off);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            if i + 1 < n {
                editorial::hairline(cv, PAD + 4.0, r.1 + r.3 - 0.5, self.w - 2.0 * PAD - 8.0);
            }
            let cy = r.1 + r.3 / 2.0;
            let x = PAD + 4.0;
            if item.day {
                lite_ui::icons::sun(cv, x + 10.0, cy, 20.0, th.color("palette.accent"));
            } else {
                icons::night(cv, x + 10.0, cy, 20.0, muted);
            }
            let rm = up(item.rm_r, off);
            let left_tool = item.up_r.map_or(rm.0, |u| u.0);
            let time_right = left_tool - 8.0;
            let time_x = self.text.draw_right(cv, &item.time, time_right, (cy + size * 0.36).round(), size, Weight::Medium, fg);
            let tx = x + 32.0;
            editorial::two_lines(cv, &mut self.text, tx, r.1, r.3, &item.c.place.name, &item.sub, fg, time_x - 12.0 - tx);
            if let Some(u) = item.up_r {
                let u = up(u, off);
                button::tool_button(cv, u.0 + 16.0, u.1 + 16.0, 32.0, lite_ui::icons::chevron_up, muted, self.fx.get(Hit::CityUp(i as u16)));
            }
            button::tool_button(cv, rm.0 + 16.0, rm.1 + 16.0, 32.0, icons::trash, th.color("palette.danger"), self.fx.get(Hit::CityRemove(i as u16)));
        }
    }

    pub fn press_world(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        match hit {
            Hit::CityUp(i) => {
                let Some(id) = self.cities.get(i as usize).map(|c| c.c.id.clone()) else { return };
                self.change(cx, |db| store::move_city(db, USER, &id, -1));
            }
            Hit::CityRemove(i) => {
                let Some(id) = self.cities.get(i as usize).map(|c| c.c.id.clone()) else { return };
                self.change(cx, |db| store::remove_city(db, USER, &id));
            }
            _ => {}
        }
    }
}
