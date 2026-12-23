//! `lite-monitor --widgets`: the "System" desktop widget (LiteAura's
//! `widget.js`).
//!
//! One process draws every placed `system` widget on its own bottom-layer
//! surface (see `lite_core::widgets::Host`). Sizes:
//!
//! - 2x1: CPU and memory, each a ring with its figure inside;
//! - 4x1: the two rings side by side with their names;
//! - 4x2: larger ones, and under them disk, temperature, network and battery
//!   (or GPU) when the machine has them.
//!
//! The ground of the card is the last minute and a half: the CPU as a hill at the
//! card's foot, the memory behind it. CPU is in the widget's own color, memory in a second one; a high reading takes
//! the theme's warning colors.
//!
//! A reading every three seconds, and only while a widget is shown: like the
//! window, the next reading waits until the compositor has presented the frame
//! of the last one. CPU and memory alone (no process scan, no disks or network)
//! unless a 4x2 widget is placed. A tap opens the window; `reload` re-reads the
//! layout, `refresh` reads now.

use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_core::widgets::{self as lw, Host, Item};
use lite_monitor_core::sampler::{Sampler, Scope, Snapshot, BASELINE};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::fill_rect;
use lite_ui::chart::{self, Series, Tone};
use lite_ui::color::fade;
use lite_ui::{i18n, theme, widget, Canvas, Text, Weight};

use crate::icons::{self, Icon};
use crate::model::{self, Locale};
use crate::APP;

const POLL: Duration = Duration::from_secs(3);
/// Readings the bars keep.
const KEEP: usize = 32;
/// How tall a full reading stands on the card, as a share of its height.
const HILL: f32 = 0.8;
const EXTRA_H: f32 = 32.0;
const EXTRA_VALUE: f32 = 13.0;
const EXTRA_LABEL: f32 = 11.0;

/// A figure of the 4x2 strip.
struct Extra {
    icon: Icon,
    value: String,
    label: String,
    tone: Tone,
    /// x of the cell and its text width, set by the layout.
    x: f32,
    w: f32,
}

/// One gauge as laid out: the ring with its figure and label, where the bars go.
#[derive(Default)]
struct Gauge {
    label: String,
    num: String,
    tone: Tone,
    /// 0..=1.
    frac: f32,
    /// Center, and the outer radius.
    ring: (f32, f32, f32),
    num_size: f32,
    /// Where the figure stands beside the ring (4x1, 4x2): x and width.
    beside: Option<(f32, f32)>,
}

/// One placed widget.
struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    gauges: [Gauge; 2],
    extras: Vec<Extra>,
    /// Top of the extras strip (its hairline).
    strip_y: f32,
    error: Option<String>,
    /// A new reading was painted: the compositor will say when it shows.
    want_frame: Cell<bool>,
}

struct Widgets {
    host: Host,
    text: Text,
    loc: Locale,
    sampler: Sampler,
    snap: Option<Arc<Snapshot>>,
    cpu: Series,
    mem: Series,
    surfs: Vec<Surf>,
    due: Instant,
    /// Every widget's last frame is still waiting to be shown (all hidden).
    waiting: bool,
}

/// Text size of the label in a ring `side` across.
fn label_size(side: f32) -> f32 {
    (side * 0.14).clamp(10.5, 13.0)
}

fn clamp_pct(v: f64) -> f32 {
    if v.is_finite() { v.clamp(0.0, 100.0) as f32 } else { 0.0 }
}

fn battery_icon(status: &str, percent: f64) -> Icon {
    if status.eq_ignore_ascii_case("charging") {
        Icon::BatteryCharging
    } else {
        Icon::Battery((percent / 25.0).round().clamp(0.0, 4.0) as u8)
    }
}

/// The figures of the 4x2 strip that this machine has (LiteAura `extras`).
fn extras(d: &Snapshot, l: Locale) -> Vec<Extra> {
    let mut out = Vec::with_capacity(4);
    let mut push = |icon, value: String, label: String, tone| out.push(Extra { icon, value, label, tone, x: 0.0, w: 0.0 });
    if let Some(root) = d.mounts.iter().find(|m| m.mount == "/").or(d.mounts.first()).filter(|m| m.total > 0) {
        let pct = root.used as f64 / root.total as f64 * 100.0;
        push(Icon::Drive, format!("{}%", model::number(pct, 0, l)), i18n::t("plugin.monitor.widget.disk").to_string(), Tone::Normal);
    }
    let temp = d.temps.iter().find(|t| t.primary && t.category == "cpu").or_else(|| d.temps.iter().max_by(|a, b| a.celsius.total_cmp(&b.celsius)));
    if let Some(t) = temp {
        let label = if t.category == "cpu" { i18n::t("plugin.monitor.widget.cpu") } else { i18n::t("plugin.monitor.temperature") };
        push(Icon::Burn, model::temp(t.celsius, l), label.to_string(), model::temp_tone(t.celsius));
    }
    let nets: Vec<_> = d.net.iter().filter(|n| n.up != Some(false)).collect();
    if !nets.is_empty() {
        let rx: f64 = nets.iter().map(|n| n.rx).sum();
        let tx: f64 = nets.iter().map(|n| n.tx).sum();
        push(Icon::Network, format!("↓ {}", model::rate(rx, l)), format!("↑ {}", model::rate(tx, l)), Tone::Normal);
    }
    if let Some(b) = d.batteries.first() {
        push(battery_icon(&b.status, b.percent), format!("{}%", model::number(b.percent, 0, l)), i18n::t("plugin.monitor.widget.battery").to_string(), Tone::Normal);
    } else if let Some(busy) = d.gpus.iter().find_map(|g| g.busy) {
        push(Icon::Monitor, format!("{}%", model::number(busy, 0, l)), i18n::t("plugin.monitor.widget.gpu").to_string(), Tone::Normal);
    }
    out.truncate(4);
    out
}

impl Widgets {
    /// What the placed widgets need: details only for a 4x2.
    fn scope(&self) -> Scope {
        Scope { processes: false, details: self.surfs.iter().any(|s| s.item.h >= 2) }
    }

    fn sample(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        match self.sampler.read(self.scope()) {
            None => self.due = now + BASELINE,
            Some(snap) => {
                self.due = now + POLL;
                let h = &snap.history;
                self.cpu.assign(h.cpu.iter().map(|v| clamp_pct(*v)));
                self.mem.assign(h.mem.iter().map(|v| clamp_pct(*v)));
                self.snap = Some(snap);
                for i in 0..self.surfs.len() {
                    self.layout(i);
                    self.surfs[i].want_frame.set(true);
                    cx.mark(self.surfs[i].id);
                }
            }
        }
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn layout(&mut self, i: usize) {
        let l = self.loc;
        let snap = self.snap.clone();
        let text = &self.text;
        let s = &mut self.surfs[i];
        s.extras.clear();
        s.error = None;
        if s.w <= 0.0 {
            return;
        }
        let f = lw::FRAME as f32;
        let card = (f, f, s.w - 2.0 * f, s.h - 2.0 * f);
        let pad_y = if s.item.h <= 1 { 12.0 } else { widget::PAD_Y };
        let c = (card.0 + widget::PAD_X, card.1 + pad_y, card.2 - 2.0 * widget::PAD_X, card.3 - 2.0 * pad_y);
        let Some(d) = snap else { return };
        if d.memory.total == 0 && d.cpu.cores.is_empty() {
            s.error = Some(i18n::t("plugin.monitor.error").to_string());
            return;
        }
        let (small, tall) = (s.item.w < 4, s.item.h >= 2);
        // The strip first: the gauges take what it leaves.
        let mut bottom = c.1 + c.3;
        if tall {
            s.extras = extras(&d, l);
            if !s.extras.is_empty() {
                s.strip_y = bottom - EXTRA_H - 10.0;
                bottom = s.strip_y - 10.0;
                let n = s.extras.len();
                let text_w: Vec<f32> = s
                    .extras
                    .iter()
                    .map(|x| 16.0 + 7.0 + text.width(&x.value, EXTRA_VALUE, Weight::Medium).max(text.width(&x.label, EXTRA_LABEL, Weight::Regular)))
                    .collect();
                let total: f32 = text_w.iter().sum();
                // Space between, or shrink every cell alike when they do not fit.
                let gap = if n > 1 { ((c.2 - total) / (n - 1) as f32).max(12.0) } else { 0.0 };
                let scale = if total + gap * (n.saturating_sub(1)) as f32 > c.2 { (c.2 - gap * (n - 1) as f32) / total } else { 1.0 };
                let mut x = c.0;
                for (e, w) in s.extras.iter_mut().zip(text_w) {
                    e.x = x;
                    e.w = w * scale;
                    x += e.w + gap;
                }
            }
        }
        let gap = if small { 14.0 } else { 18.0 };
        let gw = (c.2 - gap) / 2.0;
        let figures = [
            (clamp_pct(d.cpu.usage), i18n::t("plugin.monitor.widget.cpu")),
            (clamp_pct(d.memory.percent()), i18n::t("plugin.monitor.widget.ram")),
        ];
        for (k, (g, (pct, label))) in s.gauges.iter_mut().zip(figures).enumerate() {
            let r = (c.0 + k as f32 * (gw + gap), c.1, gw, bottom - c.1);
            let side = r.3.min(r.2);
            let cx = r.0 + if small || tall { r.2 / 2.0 } else { side / 2.0 };
            g.ring = (cx, r.1 + r.3 / 2.0, side / 2.0);
            g.num_size = (side * 0.25).round().max(14.0);
            // Inside the ring, under the figure.
            g.label = text.fit(label, label_size(side), Weight::Medium, side * 0.62);
            g.num = format!("{}%", model::number(pct as f64, 0, l));
            g.frac = pct / 100.0;
            g.tone = chart::tone(pct, 75.0, 90.0);
            g.beside = (!small && !tall).then(|| (r.0 + side + 16.0, (r.2 - side - 16.0).max(0.0)));
            if g.beside.is_some() {
                g.num_size = (side * 0.4).round().clamp(22.0, 40.0);
                g.label = label.to_string();
            }
        }
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf {
                    id: *id,
                    item: item.clone(),
                    w: 0.0,
                    h: 0.0,
                    gauges: Default::default(),
                    extras: Vec::new(),
                    strip_y: 0.0,
                    error: None,
                    want_frame: Cell::new(false),
                }),
            }
        }
        for id in fresh {
            if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
                self.layout(i);
                cx.mark(id);
            }
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let s = &self.surfs[i];
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        let card = lw::paint_card(cv, s.w, s.h);
        if let Some(msg) = &s.error {
            let mw = self.text.width(msg, 13.0, Weight::Regular);
            let (cx, cy) = (card.0 + card.2 / 2.0, card.1 + card.3 / 2.0);
            let x = cx - (16.0 + 8.0 + mw) / 2.0;
            icons::draw(cv, Icon::Warning, x + 8.0, cy, 16.0, muted);
            self.text.draw(cv, msg, x + 24.0, (cy + 13.0 * 0.36).round(), 13.0, Weight::Regular, muted);
            return;
        }
        if self.snap.is_none() {
            return;
        }
        let radius = th.num("widget.radius");
        let color = |k: usize| if k == 0 { widget::tint() } else { widget::Hue::Violet.color(&th) };
        // Under the figures, so they keep their contrast: memory first, it is steadier.
        // Both on one scale that a calm machine fills too: the rings have the figures.
        let full = self.mem.iter().chain(self.cpu.iter()).fold(30.0f32, |a, v| a.max(v * 1.15));
        for (k, series, strength) in [(1, &self.mem, 0.12), (0, &self.cpu, 0.24)] {
            let v: Vec<f32> = series.iter().map(|v| (v / full).max(0.02)).collect();
            widget::hill(cv, card, radius, &v, card.3 * HILL, fade(color(k), strength));
        }
        for (k, g) in s.gauges.iter().enumerate() {
            let (cx, cy, r) = g.ring;
            let color = chart::tone_color(g.tone, color(k));
            let line = (r * 0.17).round().max(5.0);
            widget::ring(cv, cx, cy, r - line / 2.0, line, g.frac, color, fade(color, 0.24));
            if let Some((x, w)) = g.beside {
                icons::draw(cv, if k == 0 { Icon::Cpu } else { Icon::Memory }, cx, cy, (r * 0.62).round(), color);
                self.text.draw_fit(cv, &g.num, x, (cy + g.num_size * 0.22).round(), g.num_size, Weight::Medium, fg, w);
                self.text.draw_fit(cv, &g.label, x, (cy + g.num_size * 0.22 + 17.0).round(), 13.0, Weight::Medium, muted, w);
            } else {
                self.text.draw_center(cv, &g.num, cx, (cy + g.num_size * 0.18).round(), g.num_size, Weight::Medium, fg);
                let size = label_size(2.0 * r);
                self.text.draw_center(cv, &g.label, cx, (cy + g.num_size * 0.18 + size * 1.15).round(), size, Weight::Medium, muted);
            }
        }
        if !s.extras.is_empty() {
            let c_x = card.0 + widget::PAD_X;
            fill_rect(cv, c_x, s.strip_y, card.2 - 2.0 * widget::PAD_X, 1.0, fade(fg, 0.12));
            let cy = s.strip_y + 10.0 + EXTRA_H / 2.0;
            for e in &s.extras {
                icons::draw(cv, e.icon, e.x + 8.0, cy, 16.0, muted);
                let tx = e.x + 23.0;
                let room = (e.w - 23.0).max(10.0);
                self.text.draw_fit(cv, &e.value, tx, (cy - 2.0).round(), EXTRA_VALUE, Weight::Medium, chart::tone_color(e.tone, fg), room);
                self.text.draw_fit(cv, &e.label, tx, (cy + 12.0).round(), EXTRA_LABEL, Weight::Regular, muted, room);
            }
        }
    }
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            self.surfs[i].want_frame.set(false);
            self.paint_surf(i, cv);
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        let s = &mut self.surfs[i];
        if (s.w, s.h) == (w as f32, h as f32) {
            return;
        }
        s.w = w as f32;
        s.h = h as f32;
        self.layout(i);
    }

    fn pointer(&mut self, _cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        if let Pointer::Release { button: BTN_LEFT, .. } = ev {
            lw::open_app(APP, None);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => self.sync(cx),
            "refresh" => self.due = Instant::now(),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        // Read only when some widget showed its last frame (one is on screen).
        let shown = self.surfs.iter().any(|s| cx.win(s.id).is_some_and(|w| w.configured && !w.ui.frame_pending()));
        self.waiting = !shown;
        if shown && Instant::now() >= self.due {
            self.sample(cx);
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.surfs.iter().any(|s| s.id == id && s.want_frame.get())
    }

    fn wake_in(&self) -> Option<Duration> {
        // Hidden widgets wait for the compositor, not for the clock.
        (!self.waiting).then(|| self.due.saturating_duration_since(Instant::now()) + Duration::from_millis(2))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

/// Runs the widget process until no `system` widget is placed.
pub fn run() {
    // One process draws them all: a second start only asks the first to re-read.
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    widget::character(widget::Hue::Teal);
    app::run(&lw::bus_name(APP), |cx: &mut Cx<Widgets>| {
        let mut w = Widgets {
            host: Host::default(),
            text: Text::new(),
            loc: Locale::current(),
            sampler: Sampler::default(),
            snap: None,
            cpu: Series::new(KEEP),
            mem: Series::new(KEEP),
            surfs: Vec::new(),
            due: Instant::now(),
            waiting: false,
        };
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_icons_follow_liteaura() {
        assert_eq!(battery_icon("Charging", 10.0), Icon::BatteryCharging);
        assert_eq!(battery_icon("Discharging", 10.0), Icon::Battery(0));
        assert_eq!(battery_icon("Full", 100.0), Icon::Battery(4));
        assert_eq!(battery_icon("Discharging", 60.0), Icon::Battery(2));
    }
}
