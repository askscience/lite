//! The Alarms tab: one row per alarm (the time, its label, how it repeats and
//! when it rings next), with an on/off switch and an edit button; a press on the
//! row opens the editor too.

use lite_clock_core::store::{self, Alarm, AlarmPatch};
use lite_ui::app::Cx;
use lite_ui::{button, data, editorial, i18n, widgets, Canvas, Weight, R};

use crate::model::{self, Repeat};
use crate::{icons, up, Clock, Hit, PAD, USER};

const ROW: f32 = 68.0;

pub struct AlarmItem {
    pub a: Alarm,
    pub time: String,
    pub title: String,
    /// "Every day · in 7 h 12 min" (changes with the minute).
    pub sub: String,
    pub r: R,
    pub switch_r: R,
    pub edit_r: R,
}

/// "Once", "Weekdays", or the days' short names for a custom mask.
pub fn repeat_label(mask: i64) -> String {
    match model::repeat_kind(mask) {
        Repeat::Once => i18n::t("plugin.clock.repeat.once").to_string(),
        Repeat::Daily => i18n::t("plugin.clock.repeat.daily").to_string(),
        Repeat::Weekdays => i18n::t("plugin.clock.repeat.weekdays").to_string(),
        Repeat::Weekends => i18n::t("plugin.clock.repeat.weekends").to_string(),
        Repeat::Custom => {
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

/// The line under an alarm's title.
pub fn alarm_sub(a: &Alarm, now: i64) -> String {
    let mut sub = repeat_label(a.days);
    if let Some(s) = a.snoozed_until {
        sub.push_str(" · ");
        sub.push_str(&i18n::tf("plugin.clock.alarms.snoozedUntil", &[("time", &crate::local_hm(s))]));
    } else if let (true, Some(at)) = (a.enabled, a.next_at) {
        sub.push_str(" · ");
        sub.push_str(&crate::until_label(at - now));
    }
    sub
}

impl Clock {
    pub fn load_alarms(&mut self) {
        let list = store::list_alarms(&self.db, USER).unwrap_or_else(|e| {
            eprintln!("lite-clock: {e}");
            Vec::new()
        });
        let zero = (0.0, 0.0, 0.0, 0.0);
        self.alarms = list
            .into_iter()
            .map(|a| {
                let mut time = String::new();
                model::clock_label(&mut time, a.hour, a.minute);
                let title = if a.label.is_empty() { i18n::t("plugin.clock.ring.alarm").to_string() } else { a.label.clone() };
                AlarmItem { a, time, title, sub: String::new(), r: zero, switch_r: zero, edit_r: zero }
            })
            .collect();
    }

    /// Big numerals in a wide window, smaller in a narrow one (as LiteAura's CSS).
    fn time_size(&self) -> (f32, f32) {
        if self.w < 520.0 {
            (24.0, 74.0)
        } else {
            (30.0, 96.0)
        }
    }

    pub fn layout_alarms(&mut self, y: f32) -> f32 {
        if self.alarms.is_empty() {
            return self.layout_empty(y, i18n::t("plugin.clock.alarms.emptyBody"));
        }
        let w = self.w;
        let mut y = y;
        for (i, item) in self.alarms.iter_mut().enumerate() {
            item.r = (6.0, y, w - 12.0, ROW);
            let cy = y + ROW / 2.0;
            item.edit_r = (w - PAD - 4.0 - 32.0, cy - 16.0, 32.0, 32.0);
            item.switch_r = (item.edit_r.0 - 8.0 - widgets::SWITCH_W, cy - widgets::SWITCH_H / 2.0, widgets::SWITCH_W, widgets::SWITCH_H);
            let i = i as u16;
            self.hits.push((item.r, Hit::Alarm(i), true));
            self.hits.push((item.switch_r, Hit::AlarmSwitch(i), true));
            self.hits.push((item.edit_r, Hit::AlarmEdit(i), true));
            y += ROW;
        }
        y
    }

    pub fn paint_alarms(&mut self, cv: &mut Canvas, off: f32) {
        if self.alarms.is_empty() {
            self.paint_empty(cv, off, icons::alarm, i18n::t("plugin.clock.alarms.emptyTitle"), i18n::t("plugin.clock.alarms.emptyBody"));
            return;
        }
        let th = lite_ui::theme::current();
        let (size, lead) = self.time_size();
        let n = self.alarms.len();
        for (i, item) in self.alarms.iter().enumerate() {
            let r = up(item.r, off);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let i = i as u16;
            data::row_hover(cv, r, self.fx.get(Hit::Alarm(i)));
            if i as usize + 1 < n {
                editorial::hairline(cv, PAD + 4.0, r.1 + r.3 - 0.5, self.w - 2.0 * PAD - 8.0);
            }
            let on = item.a.enabled;
            let fg = if on { th.color("palette.text") } else { th.color("palette.muted") };
            let x = PAD + 4.0;
            let tw = self.text.draw(cv, &item.time, x, (r.1 + r.3 / 2.0 + size * 0.36).round(), size, Weight::Medium, fg) - x;
            let tx = x + tw.max(lead) + 12.0;
            let sw = up(item.switch_r, off);
            editorial::two_lines(cv, &mut self.text, tx, r.1, r.3, &item.title, &item.sub, fg, sw.0 - 10.0 - tx);
            widgets::switch(cv, sw.0, sw.1, if on { 1.0 } else { 0.0 });
            let e = up(item.edit_r, off);
            button::tool_button(cv, e.0 + e.2 / 2.0, e.1 + e.3 / 2.0, 32.0, icons::pencil, th.color("palette.muted"), self.fx.get(Hit::AlarmEdit(i)));
        }
    }

    pub fn press_alarms(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        match hit {
            Hit::Alarm(i) | Hit::AlarmEdit(i) => {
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
