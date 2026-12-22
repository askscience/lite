//! The Overview: a grid of cards (Processor, Memory, one per GPU, Temperatures,
//! Disks, Network, Battery, Local AI, Busiest processes), each with a mono
//! kicker, a big figure, live sparklines and rows of figures. LiteAura:
//! `renderOverview` in `web/plugin.js`.
//!
//! Cards are rebuilt from each reading (once a second at most), laid out once
//! per reading or width, and painted from that layout. A card that the machine
//! has nothing for (no GPU, no battery, no sensors) is simply not built.

use lite_monitor_core::sampler::{self, Snapshot, SortKey};
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::chart::{self, Tone};
use lite_ui::feedback::{self, Tone as BadgeTone};
use lite_ui::text::Metrics;
use lite_ui::{i18n, theme, Canvas, Text, Weight, R};

use crate::model::{self, Locale};
use crate::Sid;

/// Narrowest a column of cards gets (LiteAura: 260 px).
const CARD_MIN: f32 = 260.0;
const PAD_TOP: f32 = 12.0;
const PAD_X: f32 = 14.0;
const PAD_BOTTOM: f32 = 14.0;
const HEAD_H: f32 = 26.0;
const SECTION_GAP: f32 = 8.0;
const CHART_H: f32 = 36.0;
const CHART_GAP: f32 = 6.0;
const ITEM_GAP: f32 = 5.0;
const NAME_MIN: f32 = 56.0;
const ROW_H: f32 = 18.0;
const PROC_H: f32 = 34.0;
const MORE_H: f32 = 28.0;
const CORES_H: f32 = 30.0;
const SUB: f32 = 12.0;
const NOTE: f32 = 11.5;
const LINE: f32 = 16.0;

/// How a sparkline's values read in its readout.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fmt {
    Percent,
    Temp,
    Rate,
}

impl Fmt {
    pub fn format(self, v: f32, l: Locale) -> String {
        match self {
            Fmt::Percent => model::percent(v as f64, l),
            Fmt::Temp => model::temp(v as f64, l),
            Fmt::Rate => model::rate(v as f64, l),
        }
    }
}

/// One sparkline of a card.
pub struct Chart {
    pub name: String,
    pub series: Sid,
    pub max: f32,
    pub fmt: Fmt,
    /// Laid out: the sparkline's rectangle, relative to the card, and the name's width.
    r: R,
    name_w: f32,
}

#[derive(PartialEq)]
pub enum Item {
    /// A line of small muted text (the CPU model), wrapped.
    Sub(String, Vec<(usize, usize)>),
    /// A note, wrapped.
    Note(String, Vec<(usize, usize)>),
    Row { label: String, value: String, tone: Tone },
    Meter { frac: f32, tone: Tone },
    /// Per-core use, 0..=100.
    Cores(Vec<f32>),
    /// "All sensors" / "Fewer sensors".
    More(String),
    /// A hairline above the full sensor list.
    Rule,
    /// A process: pid and start (it opens in Processes), name, its local AI
    /// kind, and the figures at the right.
    Proc { pid: i32, start: u64, name: String, ai: Option<&'static str>, meta: String },
}

pub struct Card {
    pub title: String,
    pub value: String,
    pub unit: String,
    pub tone: Tone,
    pub charts: Vec<Chart>,
    pub items: Vec<Item>,
    /// Items' tops, relative to the card.
    tops: Vec<f32>,
    /// Spans the whole width.
    pub wide: bool,
    /// Laid out, in content coordinates (y from the top of the scrolled area).
    pub r: R,
}

impl Card {
    fn new(title: String, wide: bool) -> Card {
        Card { title, value: String::new(), unit: String::new(), tone: Tone::Normal, charts: Vec::new(), items: Vec::new(), tops: Vec::new(), wide, r: (0.0, 0.0, 0.0, 0.0) }
    }

    fn figure(&mut self, value: String, unit: &str, tone: Tone) {
        self.value = value;
        self.unit = unit.to_string();
        self.tone = tone;
    }

    fn chart(&mut self, name: &str, series: Sid, max: f32, fmt: Fmt) {
        self.charts.push(Chart { name: name.to_uppercase(), series, max, fmt, r: (0.0, 0.0, 0.0, 0.0), name_w: 0.0 });
    }

    fn row(&mut self, label: impl Into<String>, value: impl Into<String>) {
        self.items.push(Item::Row { label: label.into(), value: value.into(), tone: Tone::Normal });
    }

    fn row_toned(&mut self, label: impl Into<String>, value: impl Into<String>, tone: Tone) {
        self.items.push(Item::Row { label: label.into(), value: value.into(), tone });
    }

    fn meter(&mut self, frac: f64, warn_full: bool) {
        let frac = if frac.is_finite() { frac.clamp(0.0, 1.0) as f32 } else { 0.0 };
        let tone = if warn_full && frac >= 0.9 { Tone::Hot } else { Tone::Normal };
        self.items.push(Item::Meter { frac, tone });
    }

    /// The rectangle of item `i` (content coordinates).
    pub fn item_rect(&self, i: usize) -> R {
        let inner = self.r.2 - 2.0 * PAD_X;
        let h = match &self.items[i] {
            Item::Sub(_, l) | Item::Note(_, l) => l.len().max(1) as f32 * lite_ui::theme::line(LINE),
            Item::Row { .. } => lite_ui::theme::line(ROW_H),
            Item::Meter { .. } => chart::METER_H,
            Item::Cores(_) => CORES_H + 6.0,
            Item::More(_) => MORE_H + 2.0,
            Item::Rule => 7.0,
            Item::Proc { .. } => lite_ui::theme::line(PROC_H),
        };
        (self.r.0 + PAD_X, self.r.1 + self.tops[i], inner, h)
    }

    /// What changed from `old` to `self`, both laid out the same way: the head
/// line, the charts whose samples moved, and the items that differ. `None`
/// when the shapes differ (the whole card then repaints).
pub fn changed(&self, old: &Card, moved: impl Fn(Sid) -> bool) -> Option<Vec<R>> {
    if self.r != old.r || self.items.len() != old.items.len() || self.charts.len() != old.charts.len() || self.tops != old.tops || self.title != old.title {
        return None;
    }
    let mut out = Vec::new();
    if self.value != old.value || self.unit != old.unit || self.tone != old.tone {
        out.push((self.r.0 + PAD_X, self.r.1 + PAD_TOP - 4.0, self.r.2 - 2.0 * PAD_X, 30.0));
    }
    for (k, (a, b)) in self.charts.iter().zip(&old.charts).enumerate() {
        if a.series != b.series || a.max != b.max || moved(a.series) {
            out.push(self.chart_rect(k));
        }
    }
    for (i, (a, b)) in self.items.iter().zip(&old.items).enumerate() {
        if a != b {
            let r = self.item_rect(i);
            out.push((r.0 - 8.0, r.1 - 2.0, r.2 + 16.0, r.3 + 4.0));
        }
    }
    Some(out)
}

    /// The rectangle of chart `k` (content coordinates).
    pub fn chart_rect(&self, k: usize) -> R {
        let r = self.charts[k].r;
        (self.r.0 + r.0, self.r.1 + r.1, r.2, r.3)
    }

    /// The "All sensors" button's rectangle, when the card has one.
    pub fn more_rect(&self, text: &Text) -> Option<R> {
        let i = self.items.iter().position(|it| matches!(it, Item::More(_)))?;
        let Item::More(label) = &self.items[i] else { return None };
        let r = self.item_rect(i);
        let w = text.width(label, 12.5, Weight::Medium) + 16.0 + 6.0 + 20.0;
        Some((r.0 - 6.0, r.1 + 2.0, w.min(r.2 + 6.0), MORE_H))
    }
}

/// The words and figures of every card from a reading.
pub fn build(d: &Snapshot, show_all_sensors: bool, l: Locale) -> Vec<Card> {
    let t = i18n::t;
    let mut cards = Vec::new();
    let h = &d.history;

    // Processor
    {
        let mut c = Card::new(t("plugin.monitor.temp.cpu").to_string(), false);
        c.figure(model::number(d.cpu.usage, 0, l), "%", Tone::Normal);
        c.chart(t("plugin.monitor.chart.usage"), Sid::Cpu, 100.0, Fmt::Percent);
        if let Some(m) = &d.cpu.model {
            c.items.push(Item::Sub(m.clone(), Vec::new()));
        }
        c.items.push(Item::Cores(d.cpu.cores.iter().map(|k| k.usage as f32).collect()));
        if d.cpu.mhz.is_some() {
            let mut f = model::mhz(d.cpu.mhz, l);
            if d.cpu.max_mhz.is_some() {
                f = format!("{f} / {}", model::mhz(d.cpu.max_mhz, l));
            }
            c.row(t("plugin.monitor.clock"), f);
        }
        let load = d.cpu.load.iter().map(|v| model::number(*v, 2, l)).collect::<Vec<_>>().join("  ");
        c.row(t("plugin.monitor.load"), load);
        cards.push(c);
    }

    // Memory
    {
        let m = &d.memory;
        let pct = if m.total > 0 { m.used as f64 / m.total as f64 * 100.0 } else { 0.0 };
        let mut c = Card::new(t("plugin.monitor.card.memory").to_string(), false);
        c.figure(model::number(pct, 0, l), "%", if pct >= 90.0 { Tone::Hot } else { Tone::Normal });
        c.chart(t("plugin.monitor.used"), Sid::Mem, 100.0, Fmt::Percent);
        c.row(t("plugin.monitor.used"), format!("{} / {}", model::bytes(m.used as f64, l), model::bytes(m.total as f64, l)));
        c.meter(pct / 100.0, true);
        c.row(t("plugin.monitor.cache"), model::bytes(m.cached as f64, l));
        if m.swap_total > 0 {
            c.row(t("plugin.monitor.swap"), format!("{} / {}", model::bytes(m.swap_used as f64, l), model::bytes(m.swap_total as f64, l)));
            c.meter(m.swap_used as f64 / m.swap_total as f64, true);
        }
        cards.push(c);
    }

    // GPUs: none on a machine whose graphics the core cannot read.
    let chart_at = d.gpus.iter().position(|g| g.busy.is_some() && !g.busy_estimated).unwrap_or(0);
    for (i, g) in d.gpus.iter().enumerate() {
        let name = if g.name.is_empty() { t("plugin.monitor.temp.gpu").to_string() } else { g.name.clone() };
        let mut c = Card::new(name, false);
        match (g.busy, g.temp) {
            (Some(b), _) => c.figure(model::number(b, 0, l), "%", Tone::Normal),
            (None, Some(tc)) => c.figure(model::temp(tc, l), "", model::temp_tone(tc)),
            _ => {}
        }
        // The history holds the busiest card's use: drawn once.
        if i == chart_at && !h.gpu.is_empty() {
            c.chart(t("plugin.monitor.chart.busy"), Sid::Gpu, 100.0, Fmt::Percent);
        }
        if let (Some(used), Some(total)) = (g.vram_used, g.vram_total) {
            c.row(t("plugin.monitor.vram"), format!("{} / {}", model::bytes(used as f64, l), model::bytes(total as f64, l)));
            c.meter(used as f64 / total as f64, true);
        }
        if let Some(tc) = g.temp {
            c.row(t("plugin.monitor.temperature"), model::temp(tc, l));
        }
        if let Some(f) = g.freq_mhz.filter(|f| *f > 0.0) {
            c.row(t("plugin.monitor.clock"), model::mhz(Some(f), l));
        }
        if let Some(p) = g.power_w {
            c.row(t("plugin.monitor.power"), format!("{} W", model::number(p, 1, l)));
        }
        if g.busy_estimated {
            c.items.push(Item::Note(t("plugin.monitor.gpuEstimated").to_string(), Vec::new()));
        }
        cards.push(c);
    }

    // Temperatures and fans
    if !d.temps.is_empty() || !d.fans.is_empty() {
        let rank = |cat: &str| ["cpu", "gpu", "storage", "battery"].iter().position(|c| *c == cat).unwrap_or(9);
        let mut primary: Vec<&lite_monitor_core::sys::Temp> = d.temps.iter().filter(|x| x.primary).collect();
        primary.sort_by_key(|x| rank(x.category));
        let lead = primary.iter().find(|x| x.category == "cpu").copied().or_else(|| d.temps.iter().max_by(|a, b| a.celsius.total_cmp(&b.celsius)));
        let mut c = Card::new(t("plugin.monitor.card.temps").to_string(), false);
        if let Some(x) = lead {
            c.figure(model::number(x.celsius, 0, l), "°C", model::temp_tone(x.celsius));
        }
        if !h.cpu_temp.is_empty() {
            let max = chart::scale_max(h.cpu_temp.iter().map(|v| *v as f32), false, 100.0);
            c.chart(model::category("cpu"), Sid::CpuTemp, max, Fmt::Temp);
        }
        for x in &primary {
            c.row_toned(model::category(x.category), model::temp(x.celsius, l), model::temp_tone(x.celsius));
        }
        for f in &d.fans {
            c.row(model::fan_label(&f.label), format!("{} rpm", model::number(f.rpm as f64, 0, l)));
        }
        if d.temps.len() > primary.len() {
            let label = if show_all_sensors {
                t("plugin.monitor.sensors.hide").to_string()
            } else {
                i18n::tf("plugin.monitor.sensors.show", &[("n", &d.temps.len().to_string())])
            };
            c.items.push(Item::More(label));
            if show_all_sensors {
                c.items.push(Item::Rule);
                let mut all: Vec<&lite_monitor_core::sys::Temp> = d.temps.iter().collect();
                all.sort_by(|a, b| b.celsius.total_cmp(&a.celsius));
                for x in all {
                    c.row_toned(x.label.clone(), model::temp(x.celsius, l), model::temp_tone(x.celsius));
                }
            }
        }
        cards.push(c);
    }

    // Disks
    if !d.mounts.is_empty() || !d.disks.is_empty() {
        let mut c = Card::new(t("plugin.monitor.card.disks").to_string(), false);
        let (read, write): (f64, f64) = d.disks.iter().fold((0.0, 0.0), |a, x| (a.0 + x.rx, a.1 + x.tx));
        c.figure(model::rate(read + write, l), "", Tone::Normal);
        let max = chart::scale_max(h.disk_read.iter().chain(&h.disk_write).map(|v| *v as f32), false, 1024.0 * 1024.0);
        c.chart(t("plugin.monitor.read"), Sid::DiskRead, max, Fmt::Rate);
        c.chart(t("plugin.monitor.write"), Sid::DiskWrite, max, Fmt::Rate);
        for m in &d.mounts {
            let free = model::bytes(m.free as f64, l);
            let total = model::bytes(m.total as f64, l);
            c.row(m.mount.clone(), i18n::tf("plugin.monitor.freeOf", &[("free", &free), ("total", &total)]));
            c.meter(if m.total > 0 { m.used as f64 / m.total as f64 } else { 0.0 }, true);
        }
        for x in &d.disks {
            c.row(x.name.clone(), format!("↓ {}  ↑ {}", model::rate(x.rx, l), model::rate(x.tx, l)));
        }
        cards.push(c);
    }

    // Network
    let ifaces: Vec<&sampler::Rate> = d.net.iter().filter(|n| n.up == Some(true) || n.rx > 0.0 || n.tx > 0.0).collect();
    if !ifaces.is_empty() {
        let mut c = Card::new(t("plugin.monitor.card.network").to_string(), false);
        let (rx, tx) = ifaces.iter().fold((0.0, 0.0), |a, x| (a.0 + x.rx, a.1 + x.tx));
        c.figure(model::rate(rx + tx, l), "", Tone::Normal);
        let max = chart::scale_max(h.net_rx.iter().chain(&h.net_tx).map(|v| *v as f32), false, 64.0 * 1024.0);
        c.chart(t("plugin.monitor.download"), Sid::NetRx, max, Fmt::Rate);
        c.chart(t("plugin.monitor.upload"), Sid::NetTx, max, Fmt::Rate);
        for n in ifaces {
            c.row(n.name.clone(), format!("↓ {}  ↑ {}", model::rate(n.rx, l), model::rate(n.tx, l)));
        }
        cards.push(c);
    }

    // Batteries
    for b in &d.batteries {
        let mut c = Card::new(t("plugin.monitor.temp.battery").to_string(), false);
        let low = b.status == "Discharging" && b.percent <= 15.0;
        c.figure(model::number(b.percent, 0, l), "%", if low { Tone::Hot } else { Tone::Normal });
        c.meter(b.percent / 100.0, false);
        c.row(t("plugin.monitor.state"), model::battery_status(&b.status));
        if let Some(w) = b.watts {
            c.row(t("plugin.monitor.power"), format!("{} W", model::number(w, 1, l)));
        }
        if let Some(m) = b.minutes_left {
            let k = if b.status == "Charging" { "plugin.monitor.toFull" } else { "plugin.monitor.left" };
            c.row(t(k), model::minutes(m));
        }
        if let Some(hl) = b.health {
            c.row(t("plugin.monitor.health"), format!("{}%", model::number(hl, 0, l)));
        }
        cards.push(c);
    }

    // Local AI and heavy GPU use
    let heavy = sampler::heavy_gpu(&d.processes);
    if !heavy.is_empty() {
        let mut c = Card::new(t("plugin.monitor.card.ai").to_string(), true);
        let vram: u64 = heavy.iter().map(|p| p.gpu_mem.unwrap_or(0)).sum();
        c.figure(if vram > 0 { model::bytes(vram as f64, l) } else { heavy.len().to_string() }, "", Tone::Normal);
        for p in &heavy {
            let mut meta = Vec::new();
            if let Some(v) = p.gpu_mem.filter(|v| *v > 0) {
                meta.push(format!("{} {}", t("plugin.monitor.vramShort"), model::bytes(v as f64, l)));
            }
            meta.push(format!("{} {}", t("plugin.monitor.ramShort"), model::bytes(p.mem as f64, l)));
            if let Some(b) = p.gpu_busy {
                meta.push(format!("{} {}", t("plugin.monitor.gpuShort"), model::percent(b, l)));
            }
            c.items.push(Item::Proc { pid: p.pid, start: p.start, name: p.name.clone(), ai: p.ai, meta: meta.join(" · ") });
        }
        cards.push(c);
    }

    // Busiest processes
    {
        let mut c = Card::new(t("plugin.monitor.card.top").to_string(), true);
        c.figure(model::number(d.processes.len() as f64, 0, l), "", Tone::Normal);
        for p in sampler::select(&d.processes, "", SortKey::Cpu, 5) {
            let meta = format!("{} {} · {}", t("plugin.monitor.col.cpu"), model::percent(p.cpu, l), model::bytes(p.mem as f64, l));
            c.items.push(Item::Proc { pid: p.pid, start: p.start, name: p.name, ai: p.ai, meta });
        }
        cards.push(c);
    }
    cards
}

/// Places the cards in a grid `w` wide (the scrolled area's width); returns the
/// content's height.
pub fn layout(cards: &mut [Card], text: &impl Metrics, w: f32, compact: bool) -> f32 {
    let (pad_top, pad_x, pad_bottom, gap) = if compact { (10.0, 10.0, 16.0, 10.0) } else { (12.0, 14.0, 18.0, 12.0) };
    let inner = (w - 2.0 * pad_x).max(40.0);
    let cols = (((inner + gap) / (CARD_MIN + gap)).floor() as usize).max(1);
    let col_w = ((inner - gap * (cols - 1) as f32) / cols as f32).floor();
    let (mut col, mut y, mut row_h) = (0usize, pad_top, 0.0f32);
    for c in cards.iter_mut() {
        if c.wide && col > 0 {
            y += row_h + gap;
            col = 0;
            row_h = 0.0;
        }
        let cw = if c.wide { inner } else { col_w };
        let x = pad_x + col as f32 * (col_w + gap);
        let h = measure(c, text, cw);
        c.r = (x, y, cw, h);
        row_h = row_h.max(h);
        col += 1;
        if c.wide || col >= cols {
            y += row_h + gap;
            col = 0;
            row_h = 0.0;
        }
    }
    if col > 0 {
        y += row_h + gap;
    }
    y - gap + pad_bottom
}

/// Lays out one card's inside for width `w`; returns its height.
fn measure(c: &mut Card, text: &impl Metrics, w: f32) -> f32 {
    let inner = w - 2.0 * PAD_X;
    let mut y = PAD_TOP + HEAD_H;
    if !c.charts.is_empty() {
        y += SECTION_GAP;
        for (k, ch) in c.charts.iter_mut().enumerate() {
            if k > 0 {
                y += CHART_GAP;
            }
            ch.name_w = text.width(&ch.name, 10.0, Weight::Mono).max(NAME_MIN).ceil();
            let x = PAD_X + ch.name_w + 8.0;
            ch.r = (x, y, (inner - ch.name_w - 8.0).max(20.0), CHART_H);
            y += CHART_H;
        }
    }
    c.tops.clear();
    if !c.items.is_empty() {
        y += SECTION_GAP;
        for (k, it) in c.items.iter_mut().enumerate() {
            if k > 0 {
                y += ITEM_GAP;
            }
            c.tops.push(y);
            y += match it {
                Item::Sub(s, lines) => {
                    lite_ui::text::wrap(text, s, SUB, Weight::Regular, inner, lines);
                    lines.len().max(1) as f32 * lite_ui::theme::line(LINE)
                }
                Item::Note(s, lines) => {
                    lite_ui::text::wrap(text, s, NOTE, Weight::Regular, inner, lines);
                    lines.len().max(1) as f32 * lite_ui::theme::line(LINE)
                }
                Item::Row { .. } => lite_ui::theme::line(ROW_H),
                Item::Meter { .. } => chart::METER_H,
                Item::Cores(_) => CORES_H + 6.0,
                Item::More(_) => MORE_H + 2.0,
                Item::Rule => 7.0,
                Item::Proc { .. } => lite_ui::theme::line(PROC_H),
            };
        }
    }
    y + PAD_BOTTOM
}

/// What a card paints with, read once per paint.
pub struct Look {
    pub text: lite_ui::tiny_skia::Color,
    pub muted: lite_ui::tiny_skia::Color,
    pub accent: lite_ui::tiny_skia::Color,
    pub plate: lite_ui::tiny_skia::Color,
    pub edge: lite_ui::tiny_skia::Color,
    pub panel: lite_ui::tiny_skia::Color,
    pub radius: f32,
}

impl Look {
    pub fn read() -> Look {
        let th = theme::current();
        Look {
            text: th.color("palette.text"),
            muted: th.color("palette.muted"),
            accent: th.color("palette.accent"),
            plate: th.color("monitor.card"),
            edge: th.color("monitor.card_edge"),
            panel: th.color("palette.panel"),
            radius: th.num("style.radius").min(14.0),
        }
    }
}

/// Paints card `c` (content coordinates on a canvas already moved by the
/// scroll). `hover(k)` is the hover of its k-th process line, `more` of its
/// sensors button; `cross` the sample under the pointer in chart k.
#[allow(clippy::too_many_arguments)]
pub fn paint(cv: &mut Canvas, text: &mut Text, c: &Card, series: &[chart::Series], lk: &Look, hover: impl Fn(usize) -> f32, more: f32, cross: Option<(usize, usize)>) {
    let r = c.r;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    fill_rrect(cv, r.0, r.1, r.2, r.3, lk.radius, lk.edge);
    fill_rrect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, lk.radius - 1.0, lk.panel);
    fill_rrect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, lk.radius - 1.0, lk.plate);
    let (x, inner) = (r.0 + PAD_X, r.2 - 2.0 * PAD_X);
    // Head: kicker and figure on one baseline.
    let base = r.1 + PAD_TOP + 20.0;
    let mut fig_w = 0.0;
    if !c.value.is_empty() {
        let fg = chart::tone_color(c.tone, lk.text);
        let uw = if c.unit.is_empty() { 0.0 } else { text.width(&c.unit, 12.0, Weight::Regular) + 2.0 };
        let vw = text.width(&c.value, 22.0, Weight::Medium);
        fig_w = vw + uw;
        let fx = x + inner - fig_w;
        text.draw(cv, &c.value, fx, base, 22.0, Weight::Medium, fg);
        if !c.unit.is_empty() {
            let uc = if c.tone == Tone::Normal { lk.muted } else { fg };
            text.draw(cv, &c.unit, fx + vw + 2.0, base, 12.0, Weight::Regular, uc);
        }
    }
    let kicker = c.title.to_uppercase();
    text.draw_fit(cv, &kicker, x, base - 2.0, 10.5, Weight::Mono, lk.muted, (inner - fig_w - 10.0).max(20.0));
    // Charts
    for (k, ch) in c.charts.iter().enumerate() {
        let cr = c.chart_rect(k);
        let cy = cr.1 + cr.3 / 2.0;
        text.draw(cv, &ch.name, x, (cy + 10.0 * 0.36).round(), 10.0, Weight::Mono, lk.muted);
        let s = &series[ch.series as usize];
        chart::sparkline(cv, cr, s, ch.max, chart::SLOTS, cross.filter(|(i, _)| *i == k).map(|(_, j)| j));
    }
    // Body
    let mut procs = 0;
    for (i, it) in c.items.iter().enumerate() {
        let ir = c.item_rect(i);
        if !cv.visible(ir.0 - 8.0, ir.1 - 2.0, ir.2 + 16.0, ir.3 + 4.0) {
            if matches!(it, Item::Proc { .. }) {
                procs += 1;
            }
            continue;
        }
        match it {
            Item::Sub(s, lines) | Item::Note(s, lines) => {
                let size = if matches!(it, Item::Sub(..)) { SUB } else { NOTE };
                let mut y = ir.1 + 12.0;
                for &(a, b) in lines {
                    if let Some(line) = s.get(a..b) {
                        text.draw(cv, line, ir.0, y.round(), size, Weight::Regular, lk.muted);
                    }
                    y += lite_ui::theme::line(LINE);
                }
            }
            Item::Row { label, value, tone } => {
                let y = (ir.1 + 13.0).round();
                let vc = chart::tone_color(*tone, lk.text);
                let vx = text.draw_right(cv, value, ir.0 + ir.2, y, 11.5, Weight::Mono, vc);
                text.draw_fit(cv, label, ir.0, y, 12.5, Weight::Regular, lk.muted, (vx - ir.0 - 10.0).max(10.0));
            }
            Item::Meter { frac, tone } => chart::meter(cv, ir, *frac, *tone),
            Item::Cores(v) => {
                let th = theme::current();
                let r = (ir.0, ir.1 + 2.0, ir.2, CORES_H);
                chart::bars(cv, r, v.iter().map(|u| Some(u / 100.0)), v.len(), 2.0, 0.02, lk.accent, th.color("control.meter_track"));
            }
            Item::More(label) => {
                if let Some(b) = c.more_rect(text) {
                    lite_ui::data::row_hover(cv, b, more);
                    let open = label == i18n::t("plugin.monitor.sensors.hide");
                    let cy = b.1 + b.3 / 2.0;
                    if open {
                        lite_ui::icons::chevron_up(cv, b.0 + 14.0, cy, 14.0, lk.text);
                    } else {
                        lite_ui::icons::chevron_down(cv, b.0 + 14.0, cy, 14.0, lk.text);
                    }
                    text.draw(cv, label, b.0 + 28.0, (cy + 12.5 * 0.36).round(), 12.5, Weight::Medium, lk.text);
                }
            }
            Item::Rule => fill_rect(cv, ir.0, ir.1, ir.2, 1.0, lk.edge),
            Item::Proc { name, ai, meta, .. } => {
                let row = (ir.0 - 6.0, ir.1, ir.2 + 12.0, ir.3);
                lite_ui::data::row_hover(cv, row, hover(procs));
                procs += 1;
                let y = (ir.1 + ir.3 / 2.0 + 13.0 * 0.36).round();
                let mx = text.draw_right(cv, meta, ir.0 + ir.2, (ir.1 + ir.3 / 2.0 + 11.0 * 0.36).round(), 11.0, Weight::Mono, lk.muted);
                let room = mx - ir.0 - 12.0;
                let badge_w = ai.map(|a| feedback::badge_width(text, a) + 6.0).unwrap_or(0.0);
                let end = text.draw_fit(cv, name, ir.0, y, 13.0, Weight::Regular, lk.text, (room - badge_w).max(20.0));
                if let Some(a) = ai {
                    let bw = feedback::badge_width(text, a);
                    feedback::badge(cv, text, end + 6.0 + bw, ir.1 + ir.3 / 2.0, a, BadgeTone::Accent);
                }
            }
        }
    }
}

/// Paints the readout of sample `j` of chart `k` of card `c`.
pub fn paint_tip(cv: &mut Canvas, text: &mut Text, c: &Card, series: &[chart::Series], k: usize, j: usize, l: Locale) {
    let Some(ch) = c.charts.get(k) else { return };
    let s = &series[ch.series as usize];
    let Some(v) = s.get(j) else { return };
    let label = ch.fmt.format(v, l);
    let cr = c.chart_rect(k);
    let x = chart::point_x(cr, chart::SLOTS, s.len(), j);
    let r = chart::tip_rect(text, cr, x, &label);
    chart::tip(cv, text, r, &label);
}

/// Where the readout of chart `k` of card `c` can show (to repaint it).
pub fn tip_area(c: &Card, k: usize) -> Option<R> {
    c.charts.get(k)?;
    let r = c.chart_rect(k);
    Some((r.0 - 80.0, r.1 - 24.0, r.2 + 160.0, r.3 + 26.0))
}

/// The process lines of a card, in order, with their rectangles.
pub fn proc_lines(c: &Card) -> impl Iterator<Item = (R, i32, u64)> + '_ {
    c.items.iter().enumerate().filter_map(|(i, it)| match it {
        Item::Proc { pid, start, .. } => {
            let r = c.item_rect(i);
            Some(((r.0 - 6.0, r.1, r.2 + 12.0, r.3), *pid, *start))
        }
        _ => None,
    })
}
