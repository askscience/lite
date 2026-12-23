//! `lite-clock --widgets`: Clock's desktop widget, "alarms" (LiteAura's
//! `widget.js` and `widget.css`).
//!
//! - 2x1: the one thing that matters now: a running timer with its countdown
//!   and pause, else the running stopwatch, else the next alarm with its switch.
//! - 2x2: the next alarm (time, when, repeat, switch) over the running and
//!   paused timers and the running stopwatch.
//! - 4x2: the alarm on the left, timers and the stopwatch on the right.
//!
//! One process draws every placed clock widget, each on its own bottom-layer
//! surface ([`lite_core::widgets::Host`]); `lite-widgets` sends `reload` when the
//! layout changes, the app sends `refresh` after every change it saves. The data
//! comes from the app's database through the core; the stopwatch from the app's
//! state file. The switch and the pause button change the database here and
//! tell the app `refresh`; a press anywhere else opens the app on the view that
//! was pressed.
//!
//! The loop ticks once a second only while a timer or the stopwatch runs, and
//! then repaints only the changing digits; otherwise it sleeps until the next
//! minute (the "in 2 h" text) or the next alarm or timer. When one is due and the
//! app is not running, the app is started: it rings (LiteAura's host scheduler).

use std::time::{Duration, Instant};

use lite_clock_core::store::{self, Alarm, AlarmPatch, Timer};
use lite_compat::db::Db;
use lite_core::widgets::{self as dw, Host};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::fill_rrect;
use lite_ui::color::fade;
use lite_ui::geom::inflate;
use lite_ui::tiny_skia::Color;
use lite_ui::icons::IconFn;
use lite_ui::widget as wui;
use lite_ui::{button, i18n, inside, widgets, Canvas, Text, Weight, R};

use crate::model::{self, Repeat, Stopwatch};
use crate::{icons, APP, USER};

const HEAD: f32 = wui::HEAD_SIZE;
const HEAD_H: f32 = wui::HEAD_H;
const ROW_H: f32 = 44.0;
const ROW_GAP: f32 = 6.0;
/// A row's countdown.
const COUNT: f32 = 17.0;
/// A pause or play button, with the ring of the time left around it: in a row and
/// on a 2x1 card.
const BTN: f32 = 34.0;
const BTN_LEAD: f32 = 52.0;
/// Cards narrower than this hide the alarm's head label (widget.css).
const NARROW: f32 = 210.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Live {
    Timer(usize),
    Stopwatch,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Switch,
    Toggle(usize),
    /// A timer or stopwatch row: opens the app on its view.
    Row(Live),
    /// Open the app, on a view (`show alarms`) or as it was.
    Open(Option<&'static str>),
}

#[derive(Clone, Copy)]
enum Label {
    Alarm,
    Timer(usize),
    Stopwatch,
    Timers,
}

#[derive(Clone, Copy)]
enum Tail {
    None,
    When,
    Paused,
}

/// What a widget surface draws, laid out for its size.
enum Part {
    Head { x: f32, y: f32, w: f32, icon: IconFn, label: Option<Label>, tail: Tail },
    /// The alarm's time, `y` its baseline.
    Time { x: f32, y: f32, size: f32 },
    Switch { x: f32, y: f32 },
    Repeat { x: f32, y: f32, w: f32 },
    Row { r: R, live: Live },
    /// The 2x1 card's big countdown.
    Lead { x: f32, y: f32, size: f32, live: Live },
    Button { cx: f32, cy: f32, d: f32, timer: usize },
    Empty(wui::EmptyBox),
}

struct View {
    id: Id,
    /// Size in cells.
    cells: (i32, i32),
    w: f32,
    h: f32,
    parts: Vec<Part>,
    /// Press targets, buttons first.
    targets: Vec<(R, Target)>,
    /// Areas that change with the seconds.
    lives: Vec<LiveArea>,
    hover: Option<Target>,
    press: Option<Target>,
}

/// Where a countdown is drawn. The 2x1 card's big one marks only the width of
/// its text (old and new), not the card's.
struct LiveArea {
    live: Live,
    r: R,
    /// Text size and the width last drawn, for the big one.
    lead: Option<(f32, f32)>,
    /// For a ring, the length of its line and how much of it was drawn, both in half
    /// pixels: it is painted again only when that changes, not with every second.
    ring: Option<(f32, i32)>,
}

/// The alarm on show.
struct AlarmShow {
    a: Alarm,
    time: String,
    /// The head label.
    title: String,
    /// "in 7 h 12 min", "Off", "Snoozed until 07:40".
    when: String,
    repeat: String,
}

struct TimerShow {
    t: Timer,
    title: String,
    count: String,
}

#[derive(Default)]
struct Data {
    ok: bool,
    alarm: Option<AlarmShow>,
    /// Running first (soonest done first), then paused.
    timers: Vec<TimerShow>,
    sw: Stopwatch,
    sw_count: String,
    /// The alarm kept on show when it is switched off.
    pinned: String,
    /// The next alarm or timer, in ms.
    due: Option<i64>,
    /// The color of the cards: the hour's.
    sky: wui::Hue,
}

pub struct Widgets {
    db: Option<Db>,
    host: Host,
    views: Vec<View>,
    text: Text,
    d: Data,
    minute: i64,
    /// The due time the app was started for (once each).
    kicked: Option<i64>,
    /// Read again then (after starting the app for something due).
    recheck: Option<i64>,
    wake: Option<Instant>,
}

/// When an alarm rings next (a snooze wins), or `None` when it is off.
fn alarm_at(a: &Alarm) -> Option<i64> {
    if !a.enabled {
        return None;
    }
    a.snoozed_until.or(a.next_at)
}

fn until_text(ms: i64) -> String {
    let (d, h, m) = model::until_parts(ms);
    let (ds, hs, ms) = (d.to_string(), h.to_string(), m.max(1).to_string());
    if d > 0 {
        i18n::tf("plugin.clock.widget.until.dh", &[("d", &ds), ("h", &hs)])
    } else if h > 0 {
        i18n::tf("plugin.clock.widget.until.hm", &[("h", &hs), ("m", &ms)])
    } else {
        i18n::tf("plugin.clock.widget.until.m", &[("m", &ms)])
    }
}

/// The sky's color at `now`: dawn, day, dusk, night.
fn sky(now: i64) -> wui::Hue {
    use chrono::{TimeZone, Timelike};
    sky_at(chrono::Local.timestamp_millis_opt(now).single().map_or(12, |t| t.hour()))
}

const NIGHT: wui::Hue = wui::Hue::Of(96, 104, 220);

fn sky_at(hour: u32) -> wui::Hue {
    match hour {
        5..=7 => wui::Hue::Orange,
        8..=16 => wui::Hue::Sky,
        17..=20 => wui::Hue::Of(214, 96, 140),
        _ => NIGHT,
    }
}

fn repeat_text(mask: i64) -> String {
    match model::repeat_kind(mask) {
        Repeat::Once => i18n::t("plugin.clock.widget.repeat.once").to_string(),
        Repeat::Daily => i18n::t("plugin.clock.widget.repeat.daily").to_string(),
        Repeat::Weekdays => i18n::t("plugin.clock.widget.repeat.weekdays").to_string(),
        Repeat::Weekends => i18n::t("plugin.clock.widget.repeat.weekends").to_string(),
        Repeat::Custom => {
            let names = crate::alarms::weekday_names();
            (0..7).filter(|i| mask & (1 << i) != 0).map(|i| names[i]).collect::<Vec<_>>().join(" ")
        }
    }
}

fn when_text(a: &Alarm, now: i64) -> String {
    if !a.enabled {
        i18n::t("plugin.clock.widget.off").to_string()
    } else if let Some(s) = a.snoozed_until {
        i18n::tf("plugin.clock.widget.snoozed", &[("time", &crate::local_hm(s))])
    } else {
        a.next_at.map(|at| until_text(at - now)).unwrap_or_default()
    }
}

/// The stopwatch reads whole seconds here.
fn stopwatch_count(out: &mut String, sw: &Stopwatch, now: i64) {
    model::format_span(out, sw.elapsed(now) / 1000 * 1000, false, false);
}

/// The app process: told to read again, or started when it is not running (so
/// that what is due rings).
fn kick_app() {
    if lite_core::bus::send(APP, "refresh") {
        return;
    }
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| APP.to_string());
    let _ = std::process::Command::new("sh").arg("-c").arg(r#"setsid "$0" >/dev/null 2>&1 &"#).arg(exe).status();
}

impl Data {
    fn load(&mut self, db: Option<&Db>, now: i64) {
        let Some(db) = db else {
            self.ok = false;
            return;
        };
        let (alarms, timers) = match (store::list_alarms(db, USER), store::list_timers(db, USER)) {
            (Ok(a), Ok(t)) => (a, t),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("{APP}: {e}");
                self.ok = false;
                return;
            }
        };
        self.ok = true;
        self.sky = sky(now);
        self.sw = crate::load_state().1;
        stopwatch_count(&mut self.sw_count, &self.sw, now);

        // The next alarm to ring; with none on, the one on show (or the first).
        let mut on: Vec<&Alarm> = alarms.iter().filter(|a| alarm_at(a).is_some()).collect();
        on.sort_by_key(|a| alarm_at(a));
        let pick = on
            .first()
            .copied()
            .or_else(|| alarms.iter().find(|a| a.id == self.pinned))
            .or_else(|| alarms.iter().min_by_key(|a| a.hour * 60 + a.minute));
        self.pinned = pick.map(|a| a.id.clone()).unwrap_or_default();
        self.alarm = pick.map(|a| {
            let mut time = String::new();
            model::clock_label(&mut time, a.hour, a.minute);
            let title = if a.label.is_empty() { i18n::t("plugin.clock.widget.alarm") } else { &a.label };
            AlarmShow { a: a.clone(), time, title: title.to_string(), when: when_text(a, now), repeat: repeat_text(a.days) }
        });

        let mut live: Vec<Timer> = timers.into_iter().filter(|t| t.state == "running" || t.state == "paused").collect();
        live.sort_by_key(|t| (t.state != "running", t.remaining(now)));
        self.timers = live
            .into_iter()
            .map(|t| {
                let title = if t.label.is_empty() { i18n::t("plugin.clock.widget.timer").to_string() } else { t.label.clone() };
                let mut count = String::new();
                model::format_span(&mut count, t.remaining(now), false, false);
                TimerShow { title, count, t }
            })
            .collect();

        let alarm_due = alarms.iter().filter_map(alarm_at);
        let timer_due = self.timers.iter().filter(|t| t.t.state == "running").filter_map(|t| t.t.ends_at);
        self.due = alarm_due.chain(timer_due).min();
    }

    /// Returns whether anything on the cards changes with this minute.
    fn refresh_minute(&mut self, now: i64) -> bool {
        let sky = sky(now);
        let mut changed = std::mem::replace(&mut self.sky, sky) != sky;
        if let Some(a) = &mut self.alarm {
            let when = when_text(&a.a, now);
            changed |= when != a.when;
            a.when = when;
        }
        changed
    }

    fn running(&self) -> bool {
        self.sw.running() || self.timers.iter().any(|t| t.t.state == "running")
    }

    /// When a shown number changes next, while something runs.
    fn next_change(&self, now: i64) -> Option<i64> {
        let timers = self.timers.iter().filter(|t| t.t.state == "running").map(|t| {
            let left = t.t.remaining(now);
            if left <= 0 {
                now + 1000
            } else {
                now + (left - 1) % 1000 + 1
            }
        });
        let sw = self.sw.running().then(|| now + 1000 - self.sw.elapsed(now) % 1000);
        timers.chain(sw).min()
    }

    fn count(&self, live: Live) -> &str {
        match live {
            Live::Timer(i) => self.timers.get(i).map_or("", |t| t.count.as_str()),
            Live::Stopwatch => &self.sw_count,
        }
    }
}

impl View {
    fn card(&self) -> R {
        let f = dw::FRAME as f32;
        (f, f, self.w - 2.0 * f, self.h - 2.0 * f)
    }

    fn target_at(&self, x: f32, y: f32) -> Target {
        self.targets.iter().find(|(r, _)| inside(*r, x, y)).map_or(Target::Open(None), |t| t.1)
    }

    fn rect_of(&self, t: Target) -> Option<R> {
        self.targets.iter().find(|(_, k)| *k == t).map(|(r, _)| *r)
    }

    /// The alarm: head, time with the switch, and the repeat line when `sub`.
    /// Returns its height.
    fn alarm_block(&mut self, x: f32, y: f32, w: f32, size: f32, sub: bool, narrow: bool) -> f32 {
        self.parts.push(Part::Head { x, y, w, icon: icons::alarm, label: (!narrow).then_some(Label::Alarm), tail: Tail::When });
        let line = (size * 1.05).max(widgets::SWITCH_H);
        let mid = y + HEAD_H + 2.0 + line / 2.0;
        self.parts.push(Part::Time { x, y: (mid + size * 0.36).round(), size });
        let sx = x + w - widgets::SWITCH_W;
        let sy = (mid - widgets::SWITCH_H / 2.0).round();
        self.parts.push(Part::Switch { x: sx, y: sy });
        self.targets.push((inflate((sx, sy, widgets::SWITCH_W, widgets::SWITCH_H), 6.0), Target::Switch));
        let mut h = HEAD_H + 2.0 + line;
        if sub {
            self.parts.push(Part::Repeat { x, y: y + h + 14.0, w });
            h += 18.0;
        }
        self.targets.push(((x, y, w, h), Target::Open(Some("alarms"))));
        h
    }

    /// Timer rows and the stopwatch, as many as fit in `h`.
    fn side(&mut self, d: &Data, x: f32, mut y: f32, w: f32, h: f32, head: bool) {
        let bottom = y + h;
        let n = d.timers.len() + d.sw.running() as usize;
        if head {
            self.parts.push(Part::Head { x, y, w, icon: lite_ui::icons::history, label: Some(Label::Timers), tail: Tail::None });
            y += HEAD_H + wui::GAP;
        }
        // Few rows stand in the middle of a wide card's side.
        if self.cells.0 >= 4 && !head {
            let fit = (((h + ROW_GAP) / (ROW_H + ROW_GAP)).floor() as usize).max(1).min(n);
            y += ((h - fit as f32 * (ROW_H + ROW_GAP) + ROW_GAP) / 2.0).max(0.0).round();
        }
        let rows = d.timers.iter().enumerate().map(|(i, _)| Live::Timer(i)).chain(d.sw.running().then_some(Live::Stopwatch));
        for live in rows {
            if y + ROW_H > bottom + 0.5 {
                break;
            }
            let r = (x, y, w, ROW_H);
            self.parts.push(Part::Row { r, live });
            let right = match live {
                Live::Timer(i) => {
                    let (cx, cy) = (x + w - 5.0 - BTN / 2.0, y + ROW_H / 2.0);
                    self.parts.push(Part::Button { cx, cy, d: BTN, timer: i });
                    self.targets.insert(0, ((cx - BTN / 2.0, cy - BTN / 2.0, BTN, BTN), Target::Toggle(i)));
                    cx - BTN / 2.0 - 8.0
                }
                Live::Stopwatch => x + w - 10.0,
            };
            self.lives.push(LiveArea { live, r: (right - 80.0, y + 8.0, 82.0, ROW_H - 16.0), lead: None, ring: None });
            if let Live::Timer(_) = live {
                self.lives.push(LiveArea { live, r: (right + 6.0, y, x + w - right - 6.0, ROW_H), lead: None, ring: Some((BTN * 6.3, -1)) });
            }
            self.targets.push((r, Target::Row(live)));
            y += ROW_H + ROW_GAP;
        }
    }

    fn layout(&mut self, d: &Data) {
        self.parts.clear();
        self.targets.clear();
        self.lives.clear();
        let card = self.card();
        let c = wui::body(card);
        let (cw, ch) = (card.2, card.3);
        let narrow = cw <= NARROW;
        let sw_on = d.sw.running();
        if !d.ok || (d.alarm.is_none() && d.timers.is_empty() && !sw_on) {
            // The message says it all: no number to show, nothing to press.
            self.parts.push(Part::Empty(wui::empty_layout(&Text::new(), c, None)));
            return;
        }
        if self.cells.1 < 2 {
            let running = d.timers.iter().position(|t| t.t.state == "running");
            let live = match (running, sw_on, &d.alarm) {
                (Some(i), ..) => Live::Timer(i),
                (None, true, _) => Live::Stopwatch,
                (None, false, Some(_)) => {
                    let size = (0.38 * ch).clamp(26.0, 44.0);
                    let h = HEAD_H + 2.0 + (size * 1.05).max(widgets::SWITCH_H);
                    self.alarm_block(c.0, (c.1 + (c.3 - h) / 2.0).round(), c.2, size, false, narrow);
                    return;
                }
                _ => Live::Timer(0),
            };
            let size = (0.38 * ch).clamp(26.0, 44.0);
            let h = HEAD_H + 2.0 + size * 1.05;
            let top = (c.1 + (c.3 - h) / 2.0).round();
            let mut w = c.2;
            if let Live::Timer(i) = live {
                let d = BTN_LEAD;
                let (cx, cy) = (c.0 + c.2 - d / 2.0 + 2.0, c.1 + c.3 / 2.0);
                self.parts.push(Part::Button { cx, cy, d, timer: i });
                let ring = (cx - d / 2.0, cy - d / 2.0, d, d);
                self.targets.push((ring, Target::Toggle(i)));
                self.lives.push(LiveArea { live, r: ring, lead: None, ring: Some((d * 6.3, -1)) });
                w -= d + 8.0;
            }
            let (label, icon, tail, view): (Label, IconFn, Tail, &'static str) = match live {
                Live::Timer(i) => {
                    let paused = d.timers.get(i).is_some_and(|t| t.t.state == "paused");
                    (Label::Timer(i), lite_ui::icons::history, if paused { Tail::Paused } else { Tail::None }, "timers")
                }
                Live::Stopwatch => (Label::Stopwatch, icons::stopwatch, Tail::None, "stopwatch"),
            };
            self.parts.push(Part::Head { x: c.0, y: top, w, icon, label: Some(label), tail });
            let y = (top + HEAD_H + 2.0 + size * 0.86).round();
            self.parts.push(Part::Lead { x: c.0, y, size, live });
            self.lives.push(LiveArea { live, r: (c.0 - 2.0, y - size, w + 4.0, size * 1.3), lead: Some((size, w)), ring: None });
            self.targets.push((card, Target::Open(Some(view))));
            return;
        }
        let side = !d.timers.is_empty() || sw_on;
        match &d.alarm {
            Some(_) if !side => {
                let size = (0.33 * ch).min(0.24 * cw).clamp(24.0, 68.0);
                let h = HEAD_H + 2.0 + (size * 1.05).max(widgets::SWITCH_H) + 18.0;
                self.alarm_block(c.0, (c.1 + (c.3 - h) / 2.0).round(), c.2, size, true, narrow);
            }
            Some(_) if self.cells.0 >= 4 => {
                let lw = ((c.2 - 18.0) * 1.15 / 2.15).round();
                let size = (0.28 * ch).min(0.125 * cw).clamp(26.0, 56.0);
                let h = HEAD_H + 2.0 + (size * 1.05).max(widgets::SWITCH_H) + 18.0;
                self.alarm_block(c.0, (c.1 + (c.3 - h) / 2.0).round(), lw, size, true, narrow);
                let x = c.0 + lw + 18.0;
                self.side(d, x, c.1, c.0 + c.2 - x, c.3, false);
            }
            Some(_) => {
                let size = (0.25 * ch).min(0.23 * cw).clamp(24.0, 50.0);
                let h = self.alarm_block(c.0, c.1, c.2, size, true, narrow);
                let y = c.1 + h + 10.0;
                self.side(d, c.0, y, c.2, c.1 + c.3 - y, false);
            }
            None => self.side(d, c.0, c.1, c.2, c.3, true),
        }
    }

    fn paint(&self, cv: &mut Canvas, text: &mut Text, d: &Data) {
        let th = lite_ui::theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        wui::character(d.sky);
        dw::paint_card(cv, self.w, self.h);
        let accent = wui::tint();
        // The sun or the moon, where no timer lies on it.
        if self.cells.1 > 1 && d.alarm.is_some() && !self.parts.iter().any(|p| matches!(p, Part::Row { .. })) {
            wui::watermark(cv, self.card(), if d.sky == NIGHT { "ui/moon" } else { "ui/sun" }, accent);
        }
        let alarm_on = d.alarm.as_ref().is_some_and(|a| a.a.enabled);
        for p in &self.parts {
            match *p {
                Part::Head { x, y, w, icon, label, tail } => {
                    if !cv.visible(x, y, w, HEAD_H) {
                        continue;
                    }
                    icon(cv, x + 7.5, y + HEAD_H / 2.0, 15.0, accent);
                    let base = (y + HEAD_H / 2.0 + HEAD * 0.36).round();
                    let (tail_s, tail_c) = match tail {
                        Tail::None => ("", muted),
                        Tail::When => (d.alarm.as_ref().map_or("", |a| a.when.as_str()), if alarm_on { accent } else { muted }),
                        Tail::Paused => (i18n::t("plugin.clock.widget.paused"), muted),
                    };
                    let left = if tail_s.is_empty() { x + w } else { text.draw_right(cv, tail_s, x + w, base, HEAD, Weight::Regular, tail_c) };
                    let label = match label {
                        None => "",
                        Some(Label::Alarm) => d.alarm.as_ref().map_or("", |a| a.title.as_str()),
                        Some(Label::Timer(i)) => d.timers.get(i).map_or("", |t| t.title.as_str()),
                        Some(Label::Stopwatch) => i18n::t("plugin.clock.widget.stopwatch"),
                        Some(Label::Timers) => i18n::t("plugin.clock.widget.timers"),
                    };
                    let lx = x + 22.0;
                    if !label.is_empty() && left - 8.0 > lx {
                        text.draw_fit(cv, label, lx, base, HEAD, Weight::Medium, muted, left - 8.0 - lx);
                    }
                }
                Part::Time { x, y, size } => {
                    if let Some(a) = &d.alarm {
                        text.draw(cv, &a.time, x, y, size, Weight::Medium, if a.a.enabled { fg } else { muted });
                    }
                }
                Part::Switch { x, y } => {
                    widgets::switch(cv, x, y, if alarm_on { 1.0 } else { 0.0 });
                }
                Part::Repeat { x, y, w } => {
                    if let Some(a) = &d.alarm {
                        text.draw_fit(cv, &a.repeat, x, y, 12.0, Weight::Regular, muted, w);
                    }
                }
                Part::Row { r, live } => self.paint_row(cv, text, d, r, live, (fg, muted, accent)),
                Part::Lead { x, y, size, live } => {
                    text.draw(cv, d.count(live), x, y, size, Weight::Medium, accent);
                }
                Part::Button { cx, cy, d: side, timer } => {
                    let Some(t) = d.timers.get(timer).map(|t| &t.t) else { continue };
                    let icon: IconFn = if t.state == "running" { icons::pause } else { icons::play };
                    let hover = if self.hover == Some(Target::Toggle(timer)) { 1.0 } else { 0.0 };
                    let line = (side * 0.09).max(3.0);
                    let left = t.remaining(store::now_ms()) as f32 / t.duration_ms.max(1) as f32;
                    let col = if t.state == "running" { accent } else { muted };
                    wui::ring(cv, cx, cy, (side - line) / 2.0, line, left, col, fade(col, 0.22));
                    button::tool_button(cv, cx, cy, side - 2.0 * line - 2.0, icon, fg, hover);
                }
                Part::Empty(ref e) => {
                    let msg = if d.ok { i18n::t("plugin.clock.widget.empty") } else { i18n::t("plugin.clock.widget.unavailable") };
                    wui::empty(cv, text, e, icons::alarm, msg, None, false);
                }
            }
        }
    }

    fn paint_row(&self, cv: &mut Canvas, text: &mut Text, d: &Data, r: R, live: Live, colors: (Color, Color, Color)) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let (fg, muted, accent) = colors;
        let hover = self.hover == Some(Target::Row(live));
        fill_rrect(cv, r.0, r.1, r.2, r.3, 12.0, fade(accent, if hover { 0.18 } else { 0.11 }));
        let (title, paused, right) = match live {
            Live::Timer(i) => {
                let t = d.timers.get(i);
                (t.map_or("", |t| t.title.as_str()), t.is_some_and(|t| t.t.state == "paused"), r.0 + r.2 - 5.0 - BTN - 8.0)
            }
            Live::Stopwatch => (i18n::t("plugin.clock.widget.stopwatch"), false, r.0 + r.2 - 10.0),
        };
        let count = d.count(live);
        let color = match live {
            Live::Timer(_) if paused => muted,
            Live::Timer(_) => accent,
            Live::Stopwatch => fg,
        };
        let mid = r.1 + r.3 / 2.0;
        let left = text.draw_right(cv, count, right, (mid + COUNT * 0.36).round(), COUNT, Weight::Medium, color);
        let x = r.0 + 12.0;
        let max = left - 8.0 - x;
        if paused {
            text.draw_fit(cv, title, x, (mid - 1.5).round(), 13.0, Weight::Medium, fg, max);
            text.draw_fit(cv, i18n::t("plugin.clock.widget.paused"), x, (mid + 12.0).round(), 11.0, Weight::Regular, muted, max);
        } else {
            text.draw_fit(cv, title, x, (mid + 4.7).round(), 13.0, Weight::Medium, fg, max);
        }
    }
}

impl Widgets {
    fn reload(&mut self, now: i64) {
        self.d.load(self.db.as_ref(), now);
        self.minute = now / 60_000;
        for v in &mut self.views {
            v.layout(&self.d);
        }
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        // A surface id can be reused for a new item: fresh ones get a new view.
        self.views.retain(|v| self.host.item(v.id).is_some() && !fresh.contains(&v.id));
        for (id, item) in &self.host.shown {
            if self.views.iter().any(|v| v.id == *id) {
                continue;
            }
            let (_, _, w, h) = item.rect();
            let (w, h) = ((w + 2 * dw::FRAME) as f32, (h + 2 * dw::FRAME) as f32);
            let mut v = View { id: *id, cells: (item.w, item.h), w, h, parts: Vec::new(), targets: Vec::new(), lives: Vec::new(), hover: None, press: None };
            v.layout(&self.d);
            self.views.push(v);
        }
        for id in fresh {
            cx.mark(id);
        }
        if self.host.shown.is_empty() {
            cx.quit();
        }
    }

    fn repaint_all(&mut self, cx: &mut Cx<Self>) {
        for v in &self.views {
            cx.mark(v.id);
        }
    }

    /// A change made here: read again, repaint, and tell the app.
    fn changed(&mut self, cx: &mut Cx<Self>) {
        self.reload(store::now_ms());
        self.repaint_all(cx);
        lite_core::bus::send(APP, "refresh");
    }

    fn act(&mut self, cx: &mut Cx<Self>, t: Target) {
        let now = store::now_ms();
        match t {
            Target::Switch => {
                let (Some(db), Some(a)) = (&self.db, &self.d.alarm) else { return };
                let patch = AlarmPatch { enabled: Some(!a.a.enabled), ..AlarmPatch::default() };
                if let Err(e) = store::update_alarm(db, USER, &a.a.id, patch, &chrono::Local::now()) {
                    eprintln!("{APP}: {e}");
                }
                self.changed(cx);
            }
            Target::Toggle(i) => {
                let (Some(db), Some(t)) = (&self.db, self.d.timers.get(i)) else { return };
                let op = if t.t.state == "running" { "pause" } else { "resume" };
                if let Err(e) = store::timer_op(db, USER, &t.t.id, op, None, None, now) {
                    eprintln!("{APP}: {e}");
                }
                self.changed(cx);
            }
            Target::Row(live) => {
                let view = if live == Live::Stopwatch { "show stopwatch" } else { "show timers" };
                dw::open_app(APP, Some(view));
            }
            Target::Open(view) => {
                let msg = view.map(|v| format!("show {v}"));
                dw::open_app(APP, msg.as_deref());
            }
        }
    }

    fn set_hover(&mut self, cx: &mut Cx<Self>, id: Id, t: Option<Target>) {
        let Some(v) = self.views.iter_mut().find(|v| v.id == id) else { return };
        if v.hover == t {
            return;
        }
        for r in [v.hover, t].into_iter().flatten().filter_map(|t| v.rect_of(t)) {
            cx.mark_area(id, inflate(r, 4.0));
        }
        v.hover = t;
    }

    fn plan_wake(&mut self, now_ms: i64) {
        let minute = (now_ms / 60_000 + 1) * 60_000 + 20;
        let mut at = minute;
        if let Some(n) = self.d.next_change(now_ms) {
            at = at.min(n + 5);
        }
        if let Some(d) = self.d.due.filter(|d| Some(*d) != self.kicked) {
            at = at.min(d.max(now_ms));
        }
        if let Some(r) = self.recheck {
            at = at.min(r);
        }
        self.wake = Some(Instant::now() + Duration::from_millis((at - now_ms).max(0) as u64));
    }
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(v) = self.views.iter().find(|v| v.id == id) {
            v.paint(cv, &mut self.text, &self.d);
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if let Some(v) = self.views.iter_mut().find(|v| v.id == id) {
            v.w = w as f32;
            v.h = h as f32;
            v.layout(&self.d);
        }
    }

    /// `reload`: the layout changed. `refresh`: the data changed.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => self.sync(cx),
            "refresh" => {
                self.reload(store::now_ms());
                self.repaint_all(cx);
            }
            _ => {}
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let t = self.views.iter().find(|v| v.id == id).map(|v| v.target_at(x, y));
                let t = t.filter(|t| matches!(t, Target::Row(_) | Target::Toggle(_)));
                self.set_hover(cx, id, t);
            }
            Pointer::Leave => self.set_hover(cx, id, None),
            Pointer::Press { button: BTN_LEFT, x, y } => {
                if let Some(v) = self.views.iter_mut().find(|v| v.id == id) {
                    v.press = Some(v.target_at(x, y));
                }
            }
            Pointer::Release { button: BTN_LEFT, x, y } => {
                let Some(v) = self.views.iter_mut().find(|v| v.id == id) else { return };
                let t = v.target_at(x, y);
                if v.press.take() == Some(t) {
                    self.act(cx, t);
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = store::now_ms();
        if let Some(due) = self.d.due.filter(|d| now >= *d && Some(*d) != self.kicked) {
            self.kicked = Some(due);
            self.recheck = Some(now + 1500);
            kick_app();
        }
        if self.recheck.is_some_and(|r| now >= r) {
            self.recheck = None;
            self.reload(now);
            self.repaint_all(cx);
        } else if now / 60_000 != self.minute {
            self.minute = now / 60_000;
            if self.d.refresh_minute(now) {
                self.repaint_all(cx);
            }
        }
        if self.d.running() {
            let mut changed = [false; 2];
            let mut buf = std::mem::take(&mut self.d.sw_count);
            stopwatch_count(&mut buf, &self.d.sw, now);
            changed[0] = buf != self.d.sw_count;
            self.d.sw_count = buf;
            let mut timers_changed = 0u64;
            let mut scratch = String::new();
            for (i, t) in self.d.timers.iter_mut().enumerate() {
                if t.t.state != "running" {
                    continue;
                }
                model::format_span(&mut scratch, t.t.remaining(now), false, false);
                if scratch != t.count {
                    std::mem::swap(&mut scratch, &mut t.count);
                    timers_changed |= 1 << i.min(63);
                    changed[1] = true;
                }
            }
            if changed[0] || changed[1] {
                for v in &mut self.views {
                    for a in &mut v.lives {
                        let hit = match a.live {
                            Live::Stopwatch => changed[0],
                            Live::Timer(i) => timers_changed & (1 << i.min(63)) != 0,
                        };
                        if !hit {
                            continue;
                        }
                        if let (Some((len, last)), Live::Timer(i)) = (&mut a.ring, a.live) {
                            let t = &self.d.timers[i].t;
                            let at = (t.remaining(now) as f32 / t.duration_ms.max(1) as f32 * *len) as i32;
                            if std::mem::replace(last, at) == at {
                                continue;
                            }
                        }
                        let mut r = a.r;
                        if let Some((size, last)) = &mut a.lead {
                            let w = self.text.width(self.d.count(a.live), *size, Weight::Medium);
                            r.2 = (w.max(*last) + 6.0).min(r.2);
                            *last = w;
                        }
                        cx.mark_area(v.id, r);
                    }
                }
            }
        }
        self.plan_wake(now);
    }

    fn wake_in(&self) -> Option<Duration> {
        self.wake.map(|w| w.saturating_duration_since(Instant::now()))
    }
}

/// Runs the widget process until no clock widget is left on the desktop.
pub fn run(db: Option<Db>) {
    app::run(&dw::bus_name(APP), |cx: &mut Cx<Widgets>| {
        let mut w = Widgets {
            db,
            host: Host::default(),
            views: Vec::new(),
            text: Text::new(),
            d: Data::default(),
            minute: 0,
            kicked: None,
            recheck: None,
            wake: None,
        };
        w.reload(store::now_ms());
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sky_changes_four_times_a_day() {
        assert_eq!((0..24).filter(|&h| sky_at(h) != sky_at((h + 1) % 24)).collect::<Vec<_>>(), [4, 7, 16, 20]);
    }

    #[test]
    fn alarm_due_and_open_messages() {
        let mut a = Alarm { id: "a".into(), hour: 7, minute: 30, days: 0, label: String::new(), sound: String::new(), snooze_min: 10, enabled: true, next_at: Some(1000), snoozed_until: None };
        assert_eq!(alarm_at(&a), Some(1000));
        a.snoozed_until = Some(500);
        assert_eq!(alarm_at(&a), Some(500));
        a.enabled = false;
        assert_eq!(alarm_at(&a), None);
        assert_eq!(crate::tab_of("show timers"), Some(crate::TIMERS));
        assert_eq!(crate::tab_of("show"), None);
        assert_eq!(crate::tab_of("refresh"), None);
    }
}
