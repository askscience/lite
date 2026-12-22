//! The Timers tab: the presets (saved ones, then the built in) in the menu
//! behind the button beside "+", the ones the user pinned in a line of chips
//! that start a timer at once, and a card per timer with its live countdown, a
//! progress bar and pause or resume, add a minute, restart and delete.
//!
//! A running timer repaints only its digits and its bar, once a second.

use lite_clock_core::store::{self, Timer};
use lite_ui::app::Cx;
use lite_ui::canvas::fill_rrect;
use lite_ui::color::fade;
use lite_ui::geom::inflate;
use lite_ui::icons::IconFn;
use lite_ui::pinned::{Tag, TagEvent, TagGroup, Took};
use lite_ui::{button, feedback, i18n, Canvas, Weight, R};

use crate::model::{self, BUILTIN_PRESETS};
use crate::{icons, up, Clock, Hit, PAD, USER};

const CARD_H: f32 = 144.0;
const GAP: f32 = 10.0;
const MIN_CARD: f32 = 220.0;

/// What a preset in the tags menu starts: the length and the name.
pub struct Preset {
    pub id: String,
    pub ms: i64,
    pub name: String,
}

pub struct TimerItem {
    pub t: Timer,
    pub title: String,
    pub total: String,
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
    (r.0 + 12.0, r.1 + 34.0, r.2 - 24.0, 48.0)
}

fn bar_r(r: R) -> R {
    (r.0 + 14.0, r.1 + 88.0, r.2 - 28.0, 4.0)
}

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
                let total = model::span(t.duration_ms);
                TimerItem { t, title, total, remaining, secs, frac, r: zero, tools: Vec::new() }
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
        let x = PAD + 2.0;
        let max = self.w - 2.0 * PAD - 4.0;
        let row = self.tags.row_h();
        self.tags.place(&self.text, (x, y + 2.0, if row > 0.0 { max } else { 0.0 }, row));
        self.tags_y = y + 2.0;
        let mut y = y + if row > 0.0 { row + 8.0 } else { 0.0 };
        if self.timers.is_empty() {
            return self.layout_empty(y - 24.0, i18n::t("plugin.clock.timers.emptyBody"));
        }
        let area = self.w - 2.0 * PAD;
        let cols = (((area + GAP) / (MIN_CARD + GAP)).floor() as usize).max(1);
        let cw = ((area - GAP * (cols - 1) as f32) / cols as f32).floor();
        let n = self.timers.len();
        for (i, item) in self.timers.iter_mut().enumerate() {
            let (col, row) = (i % cols, i / cols);
            let r = (PAD + col as f32 * (cw + GAP), y + row as f32 * (CARD_H + GAP), cw, CARD_H);
            item.r = r;
            item.tools.clear();
            let i = i as u16;
            let toggle = match item.t.state.as_str() {
                "running" | "paused" => Some(Hit::TimerToggle(i)),
                _ => None,
            };
            let ty = r.1 + r.3 - 12.0 - 32.0;
            for (k, hit) in toggle.into_iter().chain([Hit::TimerExtend(i), Hit::TimerRestart(i), Hit::TimerDelete(i)]).enumerate() {
                let tr = (r.0 + 8.0 + k as f32 * 36.0, ty, 32.0, 32.0);
                item.tools.push((tr, hit));
                self.hits.push((tr, hit, true));
            }
        }
        y += n.div_ceil(cols) as f32 * (CARD_H + GAP);
        y
    }

    pub fn paint_timers(&mut self, cv: &mut Canvas, off: f32) {
        let th = lite_ui::theme::current();
        let muted = th.color("palette.muted");
        self.tags.view = self.body();
        self.tags.shift_to(self.tags_y - off);
        self.tags.paint_row(cv, &mut self.text);
        if self.timers.is_empty() {
            self.paint_empty(cv, off, icons::timer, i18n::t("plugin.clock.timers.emptyTitle"), i18n::t("plugin.clock.timers.emptyBody"));
            return;
        }
        let radius = th.num("style.control_radius") + 2.0;
        let accent = th.color("palette.accent");
        let wide = self.w >= 520.0;
        for item in &self.timers {
            let r = up(item.r, off);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let done = item.t.state == "done";
            let border = if done { fade(accent, 0.45) } else { th.color("control.separator") };
            fill_rrect(cv, r.0, r.1, r.2, r.3, radius, border);
            fill_rrect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, radius - 1.0, th.color("palette.panel"));
            let total_x = self.text.draw_right(cv, &item.total, r.0 + r.2 - 14.0, r.1 + 25.0, 11.0, Weight::Mono, muted);
            self.text.draw_fit(cv, &item.title, r.0 + 14.0, r.1 + 25.0, 14.0, Weight::Medium, th.color("palette.text"), total_x - 8.0 - (r.0 + 14.0));
            let size = if wide { 40.0 } else { 34.0 };
            let fg = if item.t.state == "paused" { muted } else { th.color("palette.text") };
            let digits = if done { i18n::t("plugin.clock.timers.done") } else { item.remaining.as_str() };
            self.text.draw(cv, digits, r.0 + 14.0, r.1 + 72.0, size, Weight::Medium, fg);
            feedback::progress(cv, up(bar_r(item.r), off), item.frac, item.t.state == "paused");
            for &(tr, hit) in &item.tools {
                let tr = up(tr, off);
                let (icon, color): (IconFn, _) = match hit {
                    Hit::TimerToggle(_) if item.t.state == "running" => (icons::pause, th.color("palette.text")),
                    Hit::TimerToggle(_) => (icons::play, th.color("palette.text")),
                    Hit::TimerExtend(_) => (lite_ui::icons::plus, th.color("palette.text")),
                    Hit::TimerRestart(_) => (lite_ui::icons::refresh, th.color("palette.text")),
                    _ => (icons::trash, th.color("palette.danger")),
                };
                button::tool_button(cv, tr.0 + tr.2 / 2.0, tr.1 + tr.3 / 2.0, 32.0, icon, color, self.fx.get(hit));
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
                self.tags.open(&self.text, (self.w, self.h), None, self.preset_groups.clone(), "");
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
