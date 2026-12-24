//! The Alarms page: a tile for each alarm (the time, its label and how it repeats)
//! with its switch; a press on the tile opens the editor. The head says when the next
//! one rings.

use lite_clock_core::store::{self, Alarm, AlarmPatch};
use lite_ui::app::Cx;
use lite_ui::text::{baseline, TITLE_SPACING};
use lite_ui::{i18n, parts, theme, widgets, Canvas, Weight, R};

use crate::model::{self, Repeat};
use crate::{icons, up, Clock, Hit, USER};

pub struct AlarmItem {
    pub a: Alarm,
    pub time: String,
    /// "Work · Weekdays", "Snoozed until 07:40" (changes with the minute).
    pub sub: String,
    pub r: R,
    pub switch_r: R,
}

/// "Once", "Weekdays", or the days' short names for a custom mask.
pub fn repeat_label(mask: i64) -> String {
    match model::repeat_kind(mask) {
        Repeat::Once => i18n::t("plugin.clock.repeat.once").to_string(),
        Repeat::Daily => i18n::t("plugin.clock.repeat.daily").to_string(),
        Repeat::Weekdays => i18n::t("plugin.clock.repeat.weekdays").to_string(),
        Repeat::Weekends => i18n::t("plugin.clock.repeat.weekends").to_string(),
        Repeat::Custom => {
            if mask.count_ones() == 1 {
                // One day has room for its whole name.
                if let Some(day) = i18n::t("lite.clock.weekdays").split(',').nth(mask.trailing_zeros() as usize) {
                    return crate::face::capital(day.trim());
                }
            }
            let names = weekday_names();
            (0..7).filter(|i| mask & (1 << i) != 0).map(|i| names[i]).collect::<Vec<_>>().join(" ")
        }
    }
}

/// Short weekday names, Monday first, in the interface language.
pub fn weekday_names() -> [&'static str; 7] {
    let mut out = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let list = i18n::t("plugin.clock.editor.weekdays");
    if list.split(',').count() == 7 {
        for (slot, name) in out.iter_mut().zip(list.split(',')) {
            *slot = name.trim();
        }
    }
    out
}

/// The line under an alarm's time: its label, and how it repeats when it does or when it
/// has no label.
pub fn alarm_sub(a: &Alarm) -> String {
    let mut sub = a.label.clone();
    let mut add = |s: &str| {
        if !sub.is_empty() {
            sub.push_str(" · ");
        }
        sub.push_str(s);
    };
    if a.label.is_empty() || a.days != 0 {
        add(&repeat_label(a.days));
    }
    if let Some(s) = a.snoozed_until {
        add(&i18n::tf("plugin.clock.alarms.snoozedUntil", &[("time", &crate::local_hm(s))]));
    }
    sub
}

/// The time of a tile and the muted line under it, in the room left of `right`; returns
/// where the time ends.
pub fn time_and_line(cv: &mut Canvas, text: &mut lite_ui::Text, r: R, right: f32, time: &str, line: &str, alpha: f32) -> f32 {
    let th = theme::current();
    let ink = |key: &str| lite_ui::color::fade(th.color(key), alpha);
    let (x, y) = (r.0 + parts::TILE_X, r.1 + parts::TILE_Y);
    let end = text.draw_spaced(cv, time, x, baseline(y, TIME_LINE, TIME), TIME, Weight::Light, TITLE_SPACING, ink("palette.text"));
    text.draw_fit(cv, line, x, baseline(y + TIME_LINE, 20.3, 14.0), parts::SMALL, Weight::Regular, ink("palette.muted"), right - x);
    end
}

/// The light over a tile that can be pressed.
pub fn tile_hover(cv: &mut Canvas, r: R, hover: f32) {
    if hover > 0.0 {
        let th = theme::current();
        lite_ui::canvas::fill_rrect(cv, r.0, r.1, r.2, r.3, th.round(16.0), lite_ui::color::fade(th.color("palette.text"), 0.05 * hover));
    }
}

/// The time of a tile, and its line.
pub const TIME: f32 = 34.0;
pub const TIME_LINE: f32 = 49.3;

impl Clock {
    pub fn load_alarms(&mut self) {
        let list = store::list_alarms(&self.db, USER).unwrap_or_else(|e| {
            eprintln!("lite-clock: {e}");
            Vec::new()
        });
        let zero = (0.0, 0.0, 0.0, 0.0);
        let before = std::mem::take(&mut self.alarms);
        self.alarms = list
            .into_iter()
            .map(|a| {
                let mut time = String::new();
                model::clock_label(&mut time, a.hour, a.minute);
                AlarmItem { a, time, sub: String::new(), r: zero, switch_r: zero }
            })
            .collect();
        // The ones that ring come first. A switch does not move its tile from under the
        // pointer: the order stays as long as the alarms and their times do.
        let place = |x: &AlarmItem| before.iter().position(|b| b.a.id == x.a.id && b.time == x.time);
        if before.len() == self.alarms.len() && self.alarms.iter().all(|x| place(x).is_some()) {
            self.alarms.sort_by_key(place);
        } else {
            self.alarms.sort_by_key(|x| !x.a.enabled);
        }
    }

    pub fn layout_alarms(&mut self, y: f32) -> f32 {
        if self.alarms.is_empty() {
            return self.layout_empty(y, i18n::t("plugin.clock.alarms.emptyBody"));
        }
        for i in 0..self.alarms.len() {
            let r = self.cell(i, y);
            let sw = (r.0 + r.2 - parts::TILE_X - widgets::SWITCH_W, r.1 + (r.3 - widgets::SWITCH_H) / 2.0, widgets::SWITCH_W, widgets::SWITCH_H);
            (self.alarms[i].r, self.alarms[i].switch_r) = (r, sw);
            self.hits.push((r, Hit::Alarm(i as u16), true));
            // Easy to hit: the switch and the room around it.
            self.hits.push((lite_ui::geom::inflate(sw, 8.0), Hit::AlarmSwitch(i as u16), true));
        }
        self.cells_end(self.alarms.len(), y)
    }

    pub fn paint_alarms(&mut self, cv: &mut Canvas, off: f32) {
        if self.alarms.is_empty() {
            self.paint_empty(cv, off, icons::alarm, i18n::t("plugin.clock.alarms.emptyTitle"), i18n::t("plugin.clock.alarms.emptyBody"));
            return;
        }
        for (i, item) in self.alarms.iter().enumerate() {
            let r = up(item.r, off);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            parts::tile(cv, r);
            tile_hover(cv, r, self.fx.get(Hit::Alarm(i as u16)));
            let on = item.a.enabled;
            let sw = up(item.switch_r, off);
            time_and_line(cv, &mut self.text, r, sw.0 - 10.0, &item.time, &item.sub, 1.0);
            widgets::switch(cv, sw.0, sw.1, if on { 1.0 } else { 0.0 });
            if !on {
                // The whole tile stands back.
                let th = theme::current();
                lite_ui::canvas::fill_rrect(cv, r.0, r.1, r.2, r.3, th.round(16.0), lite_ui::color::fade(th.color("palette.background"), 0.4));
            }
        }
    }

    pub fn press_alarms(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        match hit {
            Hit::Alarm(i) => {
                let Some(a) = self.alarms.get(i as usize).map(|x| x.a.clone()) else { return };
                self.open_alarm(Some(a));
                self.page_scroll.reset();
                self.relayout(cx);
            }
            Hit::AlarmSwitch(i) => {
                let Some((id, on)) = self.alarms.get(i as usize).map(|x| (x.a.id.clone(), x.a.enabled)) else { return };
                self.change(cx, |db| {
                    let patch = AlarmPatch { enabled: Some(!on), ..AlarmPatch::default() };
                    store::update_alarm(db, USER, &id, patch, &chrono::Local::now()).map(|_| ())
                });
            }
            _ => {}
        }
    }
}
