//! The Timer page, under the stopwatch and its laps: the presets (saved ones, then the
//! built in) in the menu behind the button beside "+", the ones the user pinned in a line
//! of chips that start a timer at once, and a tile per timer with its live countdown, a
//! progress bar and pause or resume, add a minute, restart and delete.
//!
//! A running timer repaints only its digits and its bar, once a second.

use lite_clock_core::store::{self, Timer};
use lite_ui::app::Cx;
use lite_ui::button::{IconButton, ICON};
use lite_ui::canvas::fill_rrect;
use lite_ui::color::fade;
use lite_ui::geom::inflate;
use lite_ui::pinned::{Tag, TagEvent, TagGroup, Took};
use lite_ui::{feedback, i18n, parts, Canvas, R};

use crate::model::{self, BUILTIN_PRESETS};
use crate::alarms::{time_and_line, TIME_LINE};
use crate::{icons, up, Clock, Hit, USER};

const GAP: f32 = 4.0;

/// What a preset in the tags menu starts: the length and the name.
pub struct Preset {
    pub id: String,
    pub ms: i64,
    pub name: String,
}

pub struct TimerItem {
    pub t: Timer,
    /// "Pasta · 10:00".
    pub line: String,
    pub remaining: String,
    /// The whole seconds `remaining` shows.
    pub secs: i64,
    pub frac: f32,
    pub r: R,
    pub tools: Vec<(R, Hit)>,
}

/// "5 min", "1 h", or "1:30" for a preset's length.
pub fn preset_label(ms: i64) -> String {
    let (h, m, s) = model::split_span(ms);
    if h > 0 && m == 0 && s == 0 {
        i18n::tf("plugin.clock.timers.hours", &[("n", &h.to_string())])
    } else if h == 0 && m > 0 && s == 0 {
        i18n::tf("plugin.clock.timers.minutes", &[("n", &m.to_string())])
    } else {
        model::span(ms)
    }
}

/// What a timer shows at `now`: whole seconds left and how far it has gone.
fn shown(t: &Timer, now: i64) -> (i64, f32) {
    let left = t.remaining(now);
    let frac = if t.duration_ms > 0 { 1.0 - left as f32 / t.duration_ms as f32 } else { 1.0 };
    ((left + 999) / 1000, frac)
}

/// When the next running timer's display changes (epoch ms).
pub fn next_second(timers: &[TimerItem], now: i64) -> Option<i64> {
    timers
        .iter()
        .filter(|x| x.t.state == "running")
        .filter_map(|x| x.t.ends_at)
        .filter(|&end| end > now)
        .map(|end| now + (end - now - 1) % 1000 + 3)
        .min()
}

/// The digits of a card in `r`.
fn digits_r(r: R) -> R {
    (r.0 + parts::TILE_X - 4.0, r.1 + parts::TILE_Y, r.2 - 2.0 * parts::TILE_X - TOOLS_W, TIME_LINE)
}

fn bar_r(r: R) -> R {
    (r.0 + parts::TILE_X, r.1 + r.3 - 11.0, r.2 - 2.0 * parts::TILE_X, 4.0)
}

/// The four buttons of a tile.
const TOOLS_W: f32 = 4.0 * ICON + 3.0 * GAP;

impl Clock {
    pub fn load_timers(&mut self) {
        let now = store::now_ms();
        let list = store::list_timers(&self.db, USER).unwrap_or_else(|e| {
            eprintln!("lite-clock: {e}");
            Vec::new()
        });
        let zero = (0.0, 0.0, 0.0, 0.0);
        self.timers = list
            .into_iter()
            .map(|t| {
                let (secs, frac) = shown(&t, now);
                let mut remaining = String::with_capacity(12);
                model::format_span(&mut remaining, secs * 1000, false, false);
                let title = if t.label.is_empty() { i18n::t("plugin.clock.ring.timer").to_string() } else { t.label.clone() };
                let line = format!("{title} · {}", model::span(t.duration_ms));
                TimerItem { t, line, remaining, secs, frac, r: zero, tools: Vec::new() }
            })
            .collect();
        let saved = store::list_presets(&self.db, USER).unwrap_or_default();
        let mut groups = [TagGroup::default(), TagGroup::default()];
        self.presets.clear();
        for p in &saved {
            let (name, ms) = (p["label"].as_str().unwrap_or(""), p["duration_ms"].as_i64().unwrap_or(0));
            let id = format!("preset:{}", p["id"].as_str().unwrap_or(""));
            let label = if name.is_empty() { model::span(ms) } else { format!("{name} {}", model::span(ms)) };
            groups[0].tags.push(Tag::new(&*id, label, "ui/star"));
            self.presets.push(Preset { id, ms, name: name.into() });
        }
        for ms in BUILTIN_PRESETS.iter().map(|m| m * 60_000) {
            let id = format!("timer:{ms}");
            groups[1].tags.push(Tag::new(&*id, preset_label(ms), "ui/history"));
            self.presets.push(Preset { id, ms, name: String::new() });
        }
        self.preset_groups = groups.into_iter().filter(|g| !g.tags.is_empty()).collect();
        self.tags.know(&self.preset_groups);
    }

    pub fn layout_timers(&mut self, y: f32) -> f32 {
        let mut y = self.layout_laps(y);
        let row = self.tags.row_h();
        let x = self.pad();
        let max = if row > 0.0 { self.w - 2.0 * x } else { 0.0 };
        self.tags.place(&self.text, (x, y + 2.0, max, row));
        self.tags_y = y + 2.0;
        y += if row > 0.0 { row + 10.0 } else { 0.0 };
        if self.timers.is_empty() {
            return self.layout_empty(y - 24.0, i18n::t("plugin.clock.timers.emptyBody"));
        }
        for i in 0..self.timers.len() {
            let r = self.cell(i, y);
            let item = &mut self.timers[i];
            item.r = r;
            item.tools.clear();
            let n = i as u16;
            let toggle = matches!(item.t.state.as_str(), "running" | "paused").then_some(Hit::TimerToggle(n));
            let mut x = r.0 + r.2 - parts::TILE_X + 6.0;
            for hit in [Some(Hit::TimerDelete(n)), Some(Hit::TimerRestart(n)), Some(Hit::TimerExtend(n)), toggle].into_iter().flatten() {
                x -= ICON;
                let tr = (x, r.1 + (r.3 - ICON) / 2.0 - 4.0, ICON, ICON);
                x -= GAP;
                item.tools.push((tr, hit));
                self.hits.push((tr, hit, true));
            }
        }
        self.cells_end(self.timers.len(), y)
    }

    pub fn paint_timers(&mut self, cv: &mut Canvas, off: f32) {
        let th = lite_ui::theme::current();
        self.paint_laps(cv, off);
        self.tags.view = self.body();
        self.tags.shift_to(self.tags_y - off);
        self.tags.paint_row(cv, &mut self.text);
        if self.timers.is_empty() {
            self.paint_empty(cv, off, icons::timer, i18n::t("plugin.clock.timers.emptyTitle"), i18n::t("plugin.clock.timers.emptyBody"));
            return;
        }
        for item in &self.timers {
            let r = up(item.r, off);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let (done, paused) = (item.t.state == "done", item.t.state == "paused");
            parts::tile(cv, r);
            if done {
                fill_rrect(cv, r.0, r.1, r.2, r.3, th.round(16.0), fade(th.color("palette.accent"), 0.16));
            }
            let digits = if done { i18n::t("plugin.clock.timers.done") } else { item.remaining.as_str() };
            let right = item.tools.last().map_or(r.0 + r.2, |t| t.0 .0) - 8.0;
            time_and_line(cv, &mut self.text, r, right, digits, &item.line, if paused { 0.6 } else { 1.0 });
            feedback::progress(cv, up(bar_r(item.r), off), item.frac, paused);
            for &(tr, hit) in &item.tools {
                let icon = match hit {
                    Hit::TimerToggle(_) if paused => "ui/play",
                    Hit::TimerToggle(_) => "ui/pause",
                    Hit::TimerExtend(_) => "ui/plus",
                    Hit::TimerRestart(_) => "ui/refresh",
                    _ => "ui/trash",
                };
                IconButton::new(icon).paint(cv, up(tr, off), self.fx.get(hit));
            }
        }
    }

    /// Updates the running timers' digits; repaints only those that changed.
    pub fn tick_timers(&mut self, cx: &mut Cx<Self>, now: i64) {
        let off = self.offset();
        for item in &mut self.timers {
            if item.t.state != "running" {
                continue;
            }
            let (secs, frac) = shown(&item.t, now);
            if secs == item.secs {
                continue;
            }
            item.secs = secs;
            item.frac = frac;
            model::format_span(&mut item.remaining, secs * 1000, false, false);
            cx.mark_area(self.id, up(digits_r(item.r), off));
            cx.mark_area(self.id, inflate(up(bar_r(item.r), off), 1.0));
        }
    }

    /// What the tags control says: opens the presets, starts one.
    pub fn tags_did(&mut self, cx: &mut Cx<Self>, took: Took) -> bool {
        if let Some(r) = took.mark {
            cx.mark_area(self.id, r);
        }
        match took.event {
            Some(TagEvent::Open) => {
                let at = self.top.rect_of(Hit::Tags).or(self.top.bar.more);
                self.tags.open(&self.text, (self.w, self.h), at, self.preset_groups.clone(), "");
                cx.mark(self.id);
            }
            Some(TagEvent::Apply(t) | TagEvent::Clear(t)) => {
                let Some((ms, name)) = self.presets.iter().find(|p| p.id == t.id).map(|p| (p.ms, p.name.clone())) else { return true };
                self.change(cx, |db| store::create_timer(db, USER, &name, ms, None, store::now_ms()).map(|_| ()));
            }
            Some(TagEvent::Extra(_, t)) => {
                // A saved preset is deleted, from the row too.
                if self.tags.pins.has(&t.id) {
                    self.tags.pins.toggle(&t);
                    self.tags.pins.save();
                }
                let id = t.id.trim_start_matches("preset:").to_string();
                self.change(cx, |db| store::delete_preset(db, USER, &id));
            }
            Some(TagEvent::Changed) => self.relayout(cx),
            None => {}
        }
        took.used
    }

    pub fn press_timers(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        let now = store::now_ms();
        match hit {
            Hit::TimerToggle(i) | Hit::TimerExtend(i) | Hit::TimerRestart(i) | Hit::TimerDelete(i) => {
                let Some(t) = self.timers.get(i as usize).map(|x| x.t.clone()) else { return };
                self.change(cx, |db| match hit {
                    Hit::TimerDelete(_) => store::delete_timer(db, USER, &t.id),
                    _ => {
                        let (op, ms) = match hit {
                            Hit::TimerToggle(_) if t.state == "running" => ("pause", None),
                            Hit::TimerToggle(_) => ("resume", None),
                            Hit::TimerExtend(_) => ("extend", Some(60_000)),
                            _ => ("restart", None),
                        };
                        store::timer_op(db, USER, &t.id, op, ms, None, now).map(|_| ())
                    }
                });
            }
            _ => {}
        }
    }
}
