//! The World page: a tile for each saved city with its time, day or night, the day against
//! here and the difference from the local time; move up and remove. Cities are
//! added from the search page (`editor`).

use chrono::{Offset, Timelike, Utc};
use chrono_tz::Tz;
use lite_clock_core::cities;
use lite_clock_core::store::{self, SavedCity};
use lite_ui::app::Cx;
use lite_ui::button::{IconButton, ICON};
use lite_ui::{i18n, parts, Canvas, R};

use crate::alarms::{time_and_line, TIME_LINE};
use crate::model;
use crate::{icons, up, Clock, Hit, USER};

pub struct CityItem {
    pub c: SavedCity,
    pub tz: Option<Tz>,
    pub time: String,
    /// "Tokyo · Japan · Tomorrow · 8 h ahead".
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
                item.sub = format!("{} · {}", item.c.place.name, item.c.place.country);
                continue;
            };
            let local = now.with_timezone(&tz);
            model::clock_label(&mut item.time, local.hour(), local.minute());
            item.day = cities::is_day(item.c.place.lat, item.c.place.lon, now, local.hour());
            let diff = (model::zone_offset(tz, now) - here) / 60;
            let mut sub = format!("{} · ", item.c.place.name);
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
        for i in 0..self.cities.len() {
            let r = self.cell(i, y);
            let item = &mut self.cities[i];
            item.r = r;
            item.rm_r = (r.0 + r.2 - parts::TILE_X + 6.0 - ICON, r.1 + (r.3 - ICON) / 2.0, ICON, ICON);
            item.up_r = (i > 0).then_some((item.rm_r.0 - ICON - 4.0, item.rm_r.1, ICON, ICON));
            if let Some(r) = item.up_r {
                self.hits.push((r, Hit::CityUp(i as u16), true));
            }
            self.hits.push((item.rm_r, Hit::CityRemove(i as u16), true));
        }
        self.cells_end(self.cities.len(), y)
    }

    pub fn paint_world(&mut self, cv: &mut Canvas, off: f32) {
        if self.cities.is_empty() {
            self.paint_empty(cv, off, icons::globe, i18n::t("plugin.clock.world.emptyTitle"), i18n::t("plugin.clock.world.emptyBody"));
            return;
        }
        let th = lite_ui::theme::current();
        for (i, item) in self.cities.iter().enumerate() {
            let r = up(item.r, off);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            parts::tile(cv, r);
            let right = item.up_r.unwrap_or(item.rm_r).0 - 8.0;
            let end = time_and_line(cv, &mut self.text, r, right, &item.time, &item.sub, 1.0);
            // Day or night there.
            let (x, y) = (end + 20.0, r.1 + parts::TILE_Y + TIME_LINE / 2.0);
            if item.day {
                lite_ui::icons::sun(cv, x, y, 18.0, th.color("palette.accent"));
            } else {
                icons::night(cv, x, y, 18.0, th.color("palette.muted"));
            }
            if let Some(u) = item.up_r {
                IconButton::new("ui/chevron-up").paint(cv, up(u, off), self.fx.get(Hit::CityUp(i as u16)));
            }
            IconButton::new("ui/trash").paint(cv, up(item.rm_r, off), self.fx.get(Hit::CityRemove(i as u16)));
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
