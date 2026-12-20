//! The Stopwatch tab: the time with hundredths, Lap or Reset and Start, Pause
//! or Resume, and the laps (the one in progress on top, the fastest and the
//! slowest marked from three laps on). The state is a start time plus banked
//! time, saved with the window state, so it keeps running while the app is
//! closed.
//!
//! While it runs, only the display and the running lap's time are repainted,
//! ten times a second.

use lite_ui::app::Cx;
use lite_ui::icons::IconFn;
use lite_ui::button::ButtonKind;
use lite_ui::{editorial, i18n, Canvas, Weight, R};

use crate::model::{self, Lap, Stopwatch};
use crate::{icons, text_button, up, Clock, Hit, PAD};

const ROW: f32 = 46.0;
/// How often the running display changes (ms).
const STEP_MS: i64 = 100;

pub struct LapItem {
    pub lap: Lap,
    pub index: String,
    pub title: String,
    pub total: String,
    pub split: String,
}

pub struct SwView {
    pub sw: Stopwatch,
    /// "05:09.42", updated while it runs.
    pub display: String,
    /// The lap in progress.
    pub current: String,
    pub current_title: String,
    pub current_index: String,
    pub laps: Vec<LapItem>,
    /// The hundredths `display` shows.
    shown: i64,
    pub display_r: R,
    pub size: f32,
    pub main_r: R,
    pub second_r: Option<R>,
    pub list_top: f32,
    pub split_w: f32,
    /// The next repaint while running (epoch ms), and which part it is for.
    next_paint: i64,
    lap_turn: bool,
}

impl SwView {
    pub fn new(sw: Stopwatch) -> SwView {
        let zero = (0.0, 0.0, 0.0, 0.0);
        let mut v = SwView {
            sw,
            display: String::with_capacity(16),
            current: String::with_capacity(16),
            current_title: String::new(),
            current_index: String::new(),
            laps: Vec::new(),
            shown: -1,
            display_r: zero,
            size: 56.0,
            main_r: zero,
            second_r: None,
            list_top: 0.0,
            split_w: 0.0,
            next_paint: 0,
            lap_turn: false,
        };
        v.rebuild();
        v
    }

    /// The lap rows and the shown times, after a change.
    pub fn rebuild(&mut self) {
        self.laps = self
            .sw
            .lap_rows()
            .into_iter()
            .map(|lap| {
                let mut total = String::new();
                let mut split = String::new();
                model::format_span(&mut total, lap.total, true, true);
                model::format_span(&mut split, lap.split, true, true);
                let n = lap.index.to_string();
                LapItem { lap, title: i18n::tf("plugin.clock.stopwatch.lapN", &[("n", &n)]), index: n, total, split }
            })
            .collect();
        let n = (self.laps.len() + 1).to_string();
        self.current_title = i18n::tf("plugin.clock.stopwatch.lapN", &[("n", &n)]);
        self.current_index = n;
        self.shown = -1;
        self.refresh(crate::store::now_ms());
    }

    /// The running times at `now`; true when the display changed.
    pub fn refresh(&mut self, now: i64) -> bool {
        let cs = self.sw.elapsed(now) / 10;
        if cs == self.shown && !self.display.is_empty() {
            return false;
        }
        self.shown = cs;
        model::format_span(&mut self.display, self.sw.elapsed(now), true, true);
        model::format_span(&mut self.current, self.sw.current_lap(now), true, true);
        true
    }
}

impl Clock {
    pub fn layout_stopwatch(&mut self, y: f32) -> f32 {
        let v = &mut self.sw;
        v.size = (self.w * 0.14).clamp(44.0, 96.0).round();
        v.display_r = (0.0, y + 6.0, self.w, (v.size * 1.3).round());
        let mut y = v.display_r.1 + v.display_r.3 + 10.0;
        let running = v.sw.running();
        let elapsed = v.sw.elapsed(crate::store::now_ms());
        let bw = 132.0f32.min((self.w - 2.0 * PAD - 12.0) / 2.0);
        let left = ((self.w - 2.0 * bw - 12.0) / 2.0).round();
        let second = (left, y, bw, 40.0);
        v.main_r = (left + bw + 12.0, y, bw, 40.0);
        // Reset is off while there is nothing to reset.
        v.second_r = (running || elapsed > 0).then_some(second);
        self.hits.push((v.main_r, Hit::SwMain, true));
        if let Some(r) = v.second_r {
            self.hits.push((r, Hit::SwSecondary, true));
        }
        y += 40.0 + 18.0;
        v.list_top = y;
        v.split_w = self.text.width("00:00.00", 14.0, Weight::Mono) + 4.0;
        if !v.laps.is_empty() {
            y += ROW * (v.laps.len() + 1) as f32;
        }
        y
    }

    fn current_split_r(&self) -> R {
        let v = &self.sw;
        (self.w - PAD - 6.0 - v.split_w, v.list_top + 4.0, v.split_w + 4.0, ROW - 8.0)
    }

    pub fn paint_stopwatch(&mut self, cv: &mut Canvas, off: f32) {
        let th = lite_ui::theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let v = &self.sw;
        let d = up(v.display_r, off);
        if cv.visible(d.0, d.1, d.2, d.3) {
            let w = self.text.width(&v.display, v.size, Weight::Regular);
            self.text.draw(cv, &v.display, ((self.w - w) / 2.0).round(), (d.1 + d.3 * 0.5 + v.size * 0.36).round(), v.size, Weight::Regular, fg);
        }
        let running = v.sw.running();
        let elapsed = v.sw.elapsed(crate::store::now_ms());
        let (label, icon): (&str, IconFn) = if running {
            (i18n::t("plugin.clock.stopwatch.pause"), icons::pause)
        } else if elapsed > 0 {
            (i18n::t("plugin.clock.stopwatch.resume"), icons::play)
        } else {
            (i18n::t("plugin.clock.stopwatch.start"), icons::play)
        };
        text_button(label, Some(icon), ButtonKind::Primary).paint(cv, &mut self.text, up(v.main_r, off), self.fx.get(Hit::SwMain));
        let (label, icon): (&str, IconFn) = if running {
            (i18n::t("plugin.clock.stopwatch.lap"), icons::flag)
        } else {
            (i18n::t("plugin.clock.stopwatch.reset"), lite_ui::icons::restart)
        };
        let second = v.second_r.unwrap_or((v.main_r.0 - 12.0 - v.main_r.2, v.main_r.1, v.main_r.2, v.main_r.3));
        let r = up(second, off);
        // Without its place (nothing to reset) it is disabled: drawn faint, with no hit area.
        text_button(label, Some(icon), ButtonKind::Secondary).disabled(v.second_r.is_none()).paint(cv, &mut self.text, r, self.fx.get(Hit::SwSecondary));
        if v.laps.is_empty() {
            return;
        }
        let x = PAD + 6.0;
        let right = self.w - PAD - 6.0;
        let show_total = self.w >= 520.0;
        let split_w = v.split_w;
        let mut y = v.list_top - off;
        // The lap in progress, on top.
        let rows = std::iter::once(None).chain(v.laps.iter().map(Some));
        for item in rows {
            if cv.visible(0.0, y, self.w, ROW) {
                editorial::hairline(cv, PAD, y, self.w - 2.0 * PAD);
                let base = (y + ROW / 2.0 + 4.0).round();
                let (index, title, sub, split, color) = match item {
                    None => (v.current_index.as_str(), v.current_title.as_str(), "", v.current.as_str(), fg),
                    Some(l) => {
                        let sub = if l.lap.best {
                            i18n::t("plugin.clock.stopwatch.best")
                        } else if l.lap.worst {
                            i18n::t("plugin.clock.stopwatch.worst")
                        } else {
                            ""
                        };
                        let color = if l.lap.best {
                            th.color("palette.accent")
                        } else if l.lap.worst {
                            th.color("palette.danger")
                        } else {
                            fg
                        };
                        (l.index.as_str(), l.title.as_str(), sub, l.split.as_str(), color)
                    }
                };
                self.text.draw(cv, index, x, base, 11.0, Weight::Mono, muted);
                let title_color = if item.is_none() { muted } else { fg };
                let tx = x + 34.0;
                let mut meta_x = right - split_w - 12.0;
                if show_total {
                    if let Some(l) = item {
                        meta_x = self.text.draw_right(cv, &l.total, meta_x, base, 13.0, Weight::Mono, muted) - 12.0;
                    }
                }
                editorial::two_lines(cv, &mut self.text, tx, y, ROW, title, sub, title_color, meta_x - tx);
                self.text.draw_right(cv, split, right, base, 14.0, Weight::Mono, color);
            }
            y += ROW;
        }
    }

    /// Refreshes the running display. The display and the running lap are
    /// repainted in turns: a frame repaints one small area, not the box around
    /// both (with the buttons between them).
    pub fn tick_stopwatch(&mut self, cx: &mut Cx<Self>, now: i64) {
        if !self.sw.sw.running() || now < self.sw.next_paint {
            return;
        }
        let laps = !self.sw.laps.is_empty();
        self.sw.next_paint = now + if laps { STEP_MS / 2 } else { STEP_MS };
        self.sw.refresh(now);
        let off = self.offset();
        self.sw.lap_turn = laps && !self.sw.lap_turn;
        let r = if self.sw.lap_turn { self.current_split_r() } else { self.display_mark() };
        cx.mark_area(self.id, up(r, off));
    }

    /// The part of the display the digits can cover.
    fn display_mark(&self) -> R {
        let v = &self.sw;
        let w = self.text.width(&v.display, v.size, Weight::Regular).max(self.text.width("0:00:00.00", v.size, Weight::Regular)) + 16.0;
        (((self.w - w) / 2.0).floor(), v.display_r.1, w.ceil(), v.display_r.3)
    }

    /// When the stopwatch has to be repainted next, while it runs.
    pub fn stopwatch_wake(&self) -> Option<i64> {
        self.sw.sw.running().then_some(self.sw.next_paint)
    }

    pub fn press_stopwatch(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        let now = crate::store::now_ms();
        let sw = &mut self.sw.sw;
        match hit {
            Hit::SwMain if sw.running() => sw.pause(now),
            Hit::SwMain => sw.start(now),
            Hit::SwSecondary if sw.running() => sw.lap(now),
            Hit::SwSecondary => sw.reset(),
            _ => return,
        }
        self.sw.rebuild();
        self.save_state();
        crate::notify_widgets();
        self.relayout(cx);
    }
}
