//! The Overview: the processor in the head (its use as a large figure over a live
//! graph, its cores under it), then tiles (memory, a card per GPU, temperatures and fans,
//! network, disks) and the busiest processes as rows. What the machine has nothing for
//! (no GPU, no battery, no sensors) is simply not there. LiteAura: `renderOverview` in
//! `web/plugin.js`.
//!
//! A tile shows what matters; the arrow at its top opens the rest under it (every mount's
//! drive, every network card, the last minute of memory), and "All sensors" the full list
//! of temperatures.
//!
//! The page is rebuilt from each reading (once a second at most), laid out once per
//! reading or width, and painted from that layout.

use lite_monitor_core::sampler::{self, Snapshot, SortKey};
use lite_monitor_core::sys::Temp;
use lite_ui::access::{self, Info};
use lite_ui::button::{IconButton, ICON};
use lite_ui::chart::{self, Tone};
use lite_ui::feedback::{self, Tone as BadgeTone};
use lite_ui::head::{Content, Head, Kind as HeadKind};
use lite_ui::parts::{self, ROW_PAD};
use lite_ui::text::{baseline, Metrics};
use lite_ui::{chrome, data, i18n, media, theme, Canvas, Text, Weight, R};

use crate::model::{self, Locale};
use crate::Sid;

/// Samples a graph of this page spans: a minute.
pub const SLOTS: usize = 60;

const GAP: f32 = parts::TILE_GAP;
const TILE_FOOT: f32 = parts::TILE_Y;
/// From the ring of a tile to the names beside it.
const RING_GAP: f32 = 20.0;
const GRAPH_H: f32 = 64.0;
const MORE_H: f32 = 28.0;
const NOTE: f32 = 12.5;
const NOTE_LINE: f32 = 18.1;
const LINE: f32 = 20.3;
/// Over a section's title, the title with the space under it.
const SECTION: f32 = 28.0;
const SECTION_HEAD: f32 = 35.5;
/// A process: its letter with the row's padding.
const ROW_H: f32 = 54.0;
const LETTER: f32 = 36.0;
/// The columns at the right of a row and the space between them.
pub const COL_W: f32 = 78.0;
pub const COL_W_NARROW: f32 = 64.0;
pub const COL_GAP: f32 = 14.0;
const BAR_W: f32 = 120.0;
/// The space over the cores in the head.
const CORES_TOP: f32 = 18.0;

/// How a graph's values read in its readout.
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

#[derive(PartialEq)]
pub enum Item {
    /// A ring with its figure, and names and values beside it.
    Ring { frac: f32, tone: Tone, figure: String, small: String, pairs: Vec<(String, String)> },
    Meter { label: String, frac: f32, tone: Tone, value: String },
    /// Names and values side by side.
    Line(Vec<(String, String)>),
    /// The last minute of a history; `also` reads with it.
    Graph { series: Sid, also: Option<Sid>, max: f32, fmt: Fmt },
    Bar { frac: f32, tone: Tone },
    Sub(String),
    Row { label: String, value: String, tone: Tone },
    Note(String, Vec<(usize, usize)>),
    /// "All sensors" / "Fewer sensors".
    More(String),
}

/// What a tile is about: its details stay open from one reading to the next.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Memory,
    Gpu(u8),
    Temps,
    Network,
    Disks,
    Battery(u8),
    Processor,
}

pub struct Tile {
    pub kind: Kind,
    pub title: String,
    pub items: Vec<Item>,
    /// There is more to show, and it shows.
    pub more: bool,
    pub open: bool,
    /// Items' tops, from the tile's.
    tops: Vec<f32>,
    /// Laid out, from the page's top left corner.
    pub r: R,
}

impl Tile {
    fn new(kind: Kind, title: impl Into<String>) -> Tile {
        Tile { kind, title: title.into(), items: Vec::new(), more: false, open: false, tops: Vec::new(), r: R::default() }
    }

    fn row(&mut self, label: impl Into<String>, value: impl Into<String>) {
        self.row_toned(label, value, Tone::Normal);
    }

    fn row_toned(&mut self, label: impl Into<String>, value: impl Into<String>, tone: Tone) {
        self.items.push(Item::Row { label: label.into(), value: value.into(), tone });
    }

    pub fn item_rect(&self, i: usize) -> R {
        let h = match &self.items[i] {
            Item::Ring { pairs, .. } => parts::RING.max(pairs.len() as f32 * theme::line(parts::PAIR_ROW)),
            Item::Meter { .. } => theme::line(parts::METER_ROW),
            Item::Line(_) | Item::Sub(_) => theme::line(LINE),
            Item::Graph { .. } => GRAPH_H,
            Item::Bar { .. } => chart::METER_H,
            Item::Row { .. } => theme::line(parts::PAIR_ROW),
            Item::Note(_, l) => l.len().max(1) as f32 * theme::line(NOTE_LINE),
            Item::More(_) => MORE_H,
        };
        (self.r.0 + parts::TILE_X, self.r.1 + self.tops.get(i).copied().unwrap_or(0.0), self.r.2 - 2.0 * parts::TILE_X, h)
    }

    /// The arrow that opens the rest of the tile. The temperatures have a button that
    /// says how many there are instead.
    pub fn arrow(&self) -> Option<R> {
        (self.more && self.kind != Kind::Temps).then(|| (self.r.0 + self.r.2 - ICON - 9.0, self.r.1 + 10.0, ICON, ICON))
    }

    /// The "All sensors" button.
    pub fn sensors(&self, text: &Text) -> Option<R> {
        let i = self.items.iter().position(|it| matches!(it, Item::More(_)))?;
        let Item::More(label) = &self.items[i] else { return None };
        let r = self.item_rect(i);
        let w = text.width(label, 14.0, Weight::Medium) + 42.0;
        Some((r.0 - 10.0, r.1, w.min(r.2 + 20.0), MORE_H))
    }

    /// The graphs: item and rectangle.
    pub fn graphs(&self) -> impl Iterator<Item = (usize, R)> + '_ {
        self.items.iter().enumerate().filter(|(_, it)| matches!(it, Item::Graph { .. })).map(|(i, _)| (i, self.item_rect(i)))
    }

    /// What changed from `old`, laid out the same way; `None` when the shapes differ (the
    /// whole tile then repaints).
    fn changed(&self, old: &Tile, moved: &impl Fn(Sid) -> bool, out: &mut Vec<R>) -> bool {
        if self.r != old.r || self.tops != old.tops || self.title != old.title || self.open != old.open || self.items.len() != old.items.len() {
            return false;
        }
        for (i, (a, b)) in self.items.iter().zip(&old.items).enumerate() {
            let moves = matches!(a, Item::Graph { series, also, .. } if moved(*series) || also.is_some_and(moved));
            if a != b || moves {
                let r = self.item_rect(i);
                out.push((r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0));
            }
        }
        true
    }

    fn measure(&mut self, text: &impl Metrics, w: f32) -> f32 {
        let inner = w - 2.0 * parts::TILE_X;
        for it in &mut self.items {
            if let Item::Note(s, lines) = it {
                lite_ui::text::wrap(text, s, NOTE, Weight::Regular, inner, lines);
            }
        }
        self.tops.clear();
        let mut y = parts::TILE_TITLED;
        for i in 0..self.items.len() {
            if i > 0 {
                y += match (&self.items[i - 1], &self.items[i]) {
                    (_, Item::Graph { .. }) => 14.0,
                    (Item::Bar { .. }, Item::Sub(_)) => 7.0,
                    (Item::Line(_), Item::Bar { .. }) => 22.0,
                    (_, Item::Bar { .. }) => 14.0,
                    (Item::Row { .. }, Item::Row { .. }) | (Item::Meter { .. }, Item::Meter { .. }) => 0.0,
                    (Item::Line(_), Item::Line(_)) => 5.0,
                    _ => 10.0,
                };
            }
            self.tops.push(y);
            y += self.item_rect(i).3;
        }
        // The space under a line of a list is part of the line.
        if matches!(self.items.last(), Some(Item::Row { .. })) {
            y -= 5.0;
        }
        y + TILE_FOOT
    }
}

/// A process of a list on this page; it opens in Processes.
#[derive(PartialEq)]
pub struct Proc {
    pub pid: i32,
    pub start: u64,
    pub name: String,
    pub ai: Option<&'static str>,
    /// Under the name: what a local AI uses.
    small: String,
    frac: f32,
    cpu: String,
    mem: String,
}

pub struct Section {
    title: String,
    pub rows: Vec<Proc>,
    /// Where its title is, from the page's top.
    top: f32,
}

/// The page: its head, the tiles before and after the processes, and those.
#[derive(Default)]
pub struct Page {
    pub head: Head,
    eyebrow: String,
    usage: String,
    sub: String,
    cores: Vec<f32>,
    pub tiles: Vec<Tile>,
    /// How many of the tiles stand over the processes.
    main: usize,
    pub sections: Vec<Section>,
    pub h: f32,
    w: f32,
}

fn pct(used: u64, total: u64) -> f64 {
    if total > 0 { used as f64 / total as f64 * 100.0 } else { 0.0 }
}

fn full(p: f64) -> Tone {
    if p >= 90.0 { Tone::Hot } else { Tone::Normal }
}

/// The words and figures of the page from a reading. `open` says whose details show.
pub fn build(page: &mut Page, d: &Snapshot, open: impl Fn(Kind) -> bool, l: Locale) {
    let t = i18n::t;
    let h = &d.history;

    // The processor, in the head.
    let n = d.cpu.cores.len().max(1).to_string();
    page.eyebrow = format!("{} · {}", t("plugin.monitor.temp.cpu"), i18n::tf("lite.monitor.cores", &[("n", &n)]));
    page.usage = model::number(d.cpu.usage, 0, l);
    let mut sub = Vec::new();
    if let Some(m) = d.cpu.mhz {
        sub.push(model::clock(m, l));
    }
    sub.push(i18n::tf("lite.monitor.load", &[("n", &model::number(d.cpu.load[0], 1, l))]));
    if let Some(c) = d.temp("cpu") {
        sub.push(model::degrees(c, l));
    }
    page.sub = sub.join(" · ");
    page.cores.clear();
    page.cores.extend(d.cpu.cores.iter().map(|k| k.usage as f32 / 100.0));

    let mut tiles = Vec::new();
    let mut tile = |mut c: Tile, details: &mut dyn FnMut(&mut Tile)| {
        c.open = open(c.kind);
        if c.open {
            details(&mut c);
        }
        tiles.push(c);
    };

    // Memory
    {
        let m = &d.memory;
        let p = pct(m.used, m.total);
        let mut c = Tile::new(Kind::Memory, t("plugin.monitor.card.memory"));
        let mut pairs = vec![(t("plugin.monitor.used").to_string(), model::bytes(m.used as f64, l)), (t("plugin.monitor.cache").to_string(), model::bytes(m.cached as f64, l))];
        if m.swap_total > 0 {
            pairs.push((t("plugin.monitor.swap").to_string(), model::bytes(m.swap_used as f64, l)));
        }
        c.items.push(Item::Ring { frac: (p / 100.0) as f32, tone: full(p), figure: format!("{}%", model::number(p, 0, l)), small: model::bytes(m.used as f64, l), pairs });
        c.more = true;
        tile(c, &mut |c| {
            c.items.push(Item::Graph { series: Sid::Mem, also: None, max: 100.0, fmt: Fmt::Percent });
            c.row(t("plugin.monitor.used"), format!("{} / {}", model::bytes(m.used as f64, l), model::bytes(m.total as f64, l)));
            if m.swap_total > 0 {
                c.row_toned(t("plugin.monitor.swap"), format!("{} / {}", model::bytes(m.swap_used as f64, l), model::bytes(m.swap_total as f64, l)), full(pct(m.swap_used, m.swap_total)));
            }
        });
    }

    // GPUs: none on a machine whose graphics the core cannot read.
    let chart_at = d.gpus.iter().position(|g| g.busy.is_some() && !g.busy_estimated).unwrap_or(0);
    for (i, g) in d.gpus.iter().enumerate() {
        let name = if g.name.is_empty() { t("plugin.monitor.temp.gpu") } else { &g.name };
        let title = if d.gpus.len() > 1 { name } else { t("plugin.monitor.temp.gpu") };
        let mut c = Tile::new(Kind::Gpu(i as u8), title);
        let mut pairs = Vec::new();
        if let Some(f) = g.freq_mhz.filter(|f| *f > 0.0) {
            pairs.push((t("plugin.monitor.clock").to_string(), model::clock(f, l)));
        }
        if let Some(p) = g.power_w {
            pairs.push((t("plugin.monitor.power").to_string(), format!("{} W", model::number(p, if p < 10.0 { 1 } else { 0 }, l))));
        }
        if let Some(used) = g.vram_used {
            pairs.push((t("plugin.monitor.vram").to_string(), model::bytes(used as f64, l)));
        }
        let small = g.name.split_whitespace().next().unwrap_or_default().to_string();
        match (g.busy, g.temp) {
            (Some(b), _) => c.items.push(Item::Ring { frac: (b / 100.0) as f32, tone: Tone::Normal, figure: format!("{}%", model::number(b, 0, l)), small, pairs }),
            (None, Some(tc)) => c.items.push(Item::Ring { frac: (tc / 100.0) as f32, tone: model::temp_tone(tc), figure: model::degrees(tc, l), small, pairs }),
            _ => pairs.into_iter().for_each(|(k, v)| c.row(k, v)),
        }
        c.more = true;
        tile(c, &mut |c| {
            // The history holds the busiest card's use: drawn once.
            if i == chart_at && !h.gpu.is_empty() {
                c.items.push(Item::Graph { series: Sid::Gpu, also: None, max: 100.0, fmt: Fmt::Percent });
            }
            c.row(name, "");
            if let Some(tc) = g.temp {
                c.row_toned(t("plugin.monitor.temperature"), model::temp(tc, l), model::temp_tone(tc));
            }
            if let (Some(used), Some(total)) = (g.vram_used, g.vram_total) {
                c.row_toned(t("plugin.monitor.vram"), format!("{} / {}", model::bytes(used as f64, l), model::bytes(total as f64, l)), full(pct(used, total)));
            }
            if g.busy_estimated {
                c.items.push(Item::Note(t("plugin.monitor.gpuEstimated").to_string(), Vec::new()));
            }
        });
    }

    // Temperatures and fans
    if !d.temps.is_empty() || !d.fans.is_empty() {
        let rank = |cat: &str| ["cpu", "gpu", "storage", "battery"].iter().position(|c| *c == cat).unwrap_or(9);
        let mut groups: Vec<&Temp> = d.temps.iter().filter(|x| x.primary).collect();
        groups.sort_by_key(|x| rank(x.category));
        let mut c = Tile::new(Kind::Temps, t("plugin.monitor.card.temps"));
        for x in &groups {
            c.items.push(Item::Meter { label: model::category(x.category).to_string(), frac: (x.celsius / 100.0) as f32, tone: model::temp_tone(x.celsius), value: model::degrees(x.celsius, l) });
        }
        for two in d.fans.chunks(2) {
            c.items.push(Item::Line(two.iter().map(|f| (model::fan_label(&f.label), format!("{} rpm", model::number(f.rpm as f64, 0, l)))).collect()));
        }
        c.more = d.temps.len() > groups.len();
        if c.more {
            let label = if open(Kind::Temps) { t("plugin.monitor.sensors.hide").to_string() } else { i18n::tf("plugin.monitor.sensors.show", &[("n", &d.temps.len().to_string())]) };
            c.items.push(Item::More(label));
        }
        tile(c, &mut |c| {
            if !h.cpu_temp.is_empty() {
                let max = chart::scale_max(h.cpu_temp.iter().map(|v| *v as f32), false, 100.0);
                c.items.push(Item::Graph { series: Sid::CpuTemp, also: None, max, fmt: Fmt::Temp });
            }
            let mut all: Vec<&Temp> = d.temps.iter().collect();
            all.sort_by(|a, b| b.celsius.total_cmp(&a.celsius));
            for x in all {
                c.row_toned(x.label.clone(), model::temp(x.celsius, l), model::temp_tone(x.celsius));
            }
        });
    }

    // Network
    let ifaces: Vec<&sampler::Rate> = d.net.iter().filter(|n| n.up == Some(true) || n.rx > 0.0 || n.tx > 0.0).collect();
    if !ifaces.is_empty() {
        let (rx, tx) = ifaces.iter().fold((0.0, 0.0), |a, x| (a.0 + x.rx, a.1 + x.tx));
        let mut c = Tile::new(Kind::Network, t("plugin.monitor.card.network"));
        c.items.push(Item::Line(vec![(t("plugin.monitor.download").to_string(), model::rate(rx, l)), (t("plugin.monitor.upload").to_string(), model::rate(tx, l))]));
        let max = chart::scale_max(h.net_rx.iter().chain(&h.net_tx).map(|v| *v as f32), false, 64.0 * 1024.0);
        c.items.push(Item::Graph { series: Sid::NetRx, also: Some(Sid::NetTx), max, fmt: Fmt::Rate });
        c.more = true;
        tile(c, &mut |c| {
            c.items.push(Item::Graph { series: Sid::NetTx, also: Some(Sid::NetRx), max, fmt: Fmt::Rate });
            for n in &ifaces {
                c.row(n.name.clone(), format!("↓ {}  ↑ {}", model::rate(n.rx, l), model::rate(n.tx, l)));
            }
        });
    }

    // Disks
    if !d.mounts.is_empty() || !d.disks.is_empty() {
        let (read, write): (f64, f64) = d.disks.iter().fold((0.0, 0.0), |a, x| (a.0 + x.rx, a.1 + x.tx));
        let mut c = Tile::new(Kind::Disks, t("plugin.monitor.card.disks"));
        c.items.push(Item::Line(vec![(t("plugin.monitor.read").to_string(), model::rate(read, l)), (t("plugin.monitor.write").to_string(), model::rate(write, l))]));
        for m in &d.mounts {
            let p = pct(m.used, m.total);
            c.items.push(Item::Bar { frac: (p / 100.0) as f32, tone: full(p) });
            let free = i18n::tf("plugin.monitor.freeOf", &[("free", &model::bytes(m.free as f64, l)), ("total", &model::bytes(m.total as f64, l))]);
            c.items.push(Item::Sub(if d.mounts.len() > 1 { format!("{} · {free}", m.mount) } else { free }));
        }
        c.more = !d.disks.is_empty();
        tile(c, &mut |c| {
            let max = chart::scale_max(h.disk_read.iter().chain(&h.disk_write).map(|v| *v as f32), false, 1024.0 * 1024.0);
            c.items.push(Item::Graph { series: Sid::DiskRead, also: Some(Sid::DiskWrite), max, fmt: Fmt::Rate });
            c.items.push(Item::Graph { series: Sid::DiskWrite, also: Some(Sid::DiskRead), max, fmt: Fmt::Rate });
            for x in &d.disks {
                c.row(x.name.clone(), format!("↓ {}  ↑ {}", model::rate(x.rx, l), model::rate(x.tx, l)));
            }
        });
    }
    // The first graphics card stands beside the memory, further ones after the temperatures.
    if let Some(temps) = tiles.iter().position(|t| t.kind == Kind::Temps) {
        let gpus = tiles[..temps].iter().filter(|t| matches!(t.kind, Kind::Gpu(1..))).count();
        tiles[temps - gpus..=temps].rotate_right(1);
    }
    let main = tiles.len();

    // Batteries
    for (i, b) in d.batteries.iter().enumerate() {
        let mut c = Tile::new(Kind::Battery(i as u8), t("plugin.monitor.temp.battery"));
        let low = b.status == "Discharging" && b.percent <= 15.0;
        let mut pairs = vec![(t("plugin.monitor.state").to_string(), model::battery_status(&b.status).to_string())];
        if let Some(w) = b.watts {
            pairs.push((t("plugin.monitor.power").to_string(), format!("{} W", model::number(w, 1, l))));
        }
        if let Some(m) = b.minutes_left {
            let k = if b.status == "Charging" { "plugin.monitor.toFull" } else { "plugin.monitor.left" };
            pairs.push((t(k).to_string(), model::minutes(m)));
        }
        if let Some(hl) = b.health {
            pairs.push((t("plugin.monitor.health").to_string(), format!("{}%", model::number(hl, 0, l))));
        }
        c.items.push(Item::Ring { frac: (b.percent / 100.0) as f32, tone: if low { Tone::Hot } else { Tone::Normal }, figure: format!("{}%", model::number(b.percent, 0, l)), small: String::new(), pairs });
        tiles.push(c);
    }

    // What the head has no room for.
    {
        let mut c = Tile::new(Kind::Processor, t("plugin.monitor.temp.cpu"));
        if let Some(m) = &d.cpu.model {
            c.items.push(Item::Note(m.clone(), Vec::new()));
        }
        if d.cpu.mhz.is_some() {
            let mut f = model::mhz(d.cpu.mhz, l);
            if d.cpu.max_mhz.is_some() {
                f = format!("{f} / {}", model::mhz(d.cpu.max_mhz, l));
            }
            c.row(t("plugin.monitor.clock"), f);
        }
        c.row(t("plugin.monitor.load"), d.cpu.load.iter().map(|v| model::number(*v, 2, l)).collect::<Vec<_>>().join("  "));
        tiles.push(c);
    }
    page.tiles = tiles;
    page.main = main;

    // Busiest processes, then local AI and heavy GPU use (which comes and goes).
    let line = |p: &lite_monitor_core::procs::ProcInfo, small: String, top: f64| Proc {
        pid: p.pid,
        start: p.start,
        name: p.name.clone(),
        ai: p.ai,
        small,
        frac: (p.cpu / top) as f32,
        cpu: model::percent(p.cpu, l),
        mem: model::bytes(p.mem as f64, l),
    };
    page.sections.clear();
    let busy = sampler::select(&d.processes, "", SortKey::Cpu, 5);
    // The bars compare them; a quiet machine's stay short.
    let top = busy.first().map_or(0.0, |p| p.cpu).max(20.0);
    page.sections.push(Section { title: t("plugin.monitor.card.top").to_string(), rows: busy.iter().map(|p| line(p, String::new(), top)).collect(), top: 0.0 });
    let heavy = sampler::heavy_gpu(&d.processes);
    if !heavy.is_empty() {
        let rows = heavy
            .iter()
            .map(|p| {
                let mut use_ = Vec::new();
                if let Some(v) = p.gpu_mem.filter(|v| *v > 0) {
                    use_.push(format!("{} {}", t("plugin.monitor.vramShort"), model::bytes(v as f64, l)));
                }
                if let Some(b) = p.gpu_busy {
                    use_.push(format!("{} {}", t("plugin.monitor.gpuShort"), model::percent(b, l)));
                }
                line(p, use_.join(" · "), top)
            })
            .collect();
        page.sections.push(Section { title: t("plugin.monitor.card.ai").to_string(), rows, top: 0.0 });
    }
}

/// `n` tiles in rows of at most `most`, as even as they come.
fn rows_of(n: usize, most: usize) -> Vec<usize> {
    let rows = n.div_ceil(most.max(1));
    (0..rows).map(|i| n / rows + usize::from(i < n % rows)).collect()
}

impl Page {
    /// Places everything in a page `w` wide.
    pub fn layout(&mut self, text: &Text, w: f32) {
        self.w = w;
        let content = Content { kind: HeadKind::Plain, eyebrow: &self.eyebrow, figure: (&self.usage, "%"), sub: &self.sub, extra: CORES_TOP + chart::CORES_H, ..Content::default() };
        self.head.layout(text, w, &content);
        let narrow = w <= chrome::NARROW;
        let mut y = self.head.h + if narrow { 4.0 } else { 6.0 };
        let n = self.tiles.len();
        let mut main = self.main.min(n);
        let rows = if narrow {
            vec![1; main]
        } else if w <= 960.0 {
            // Two beside each other; the first of the others fills a place left free.
            main = (main + main % 2).min(n);
            rows_of(main, 2)
        } else {
            // What has a ring or meters first, three to a row; the network and the disks
            // share the next, with a further graphics card.
            let low = self.tiles[..main].iter().position(|t| matches!(t.kind, Kind::Network | Kind::Disks | Kind::Gpu(1..))).unwrap_or(main);
            if low < 2 { rows_of(main, 3) } else { [rows_of(low, 3), rows_of(main - low, 3)].concat() }
        };
        y = self.place(text, 0, &rows, y);
        for s in &mut self.sections {
            y += SECTION - GAP;
            s.top = y;
            y += SECTION_HEAD + s.rows.len() as f32 * theme::line(ROW_H) + GAP;
        }
        let rest = n - main;
        let rows = rows_of(rest, if narrow { 1 } else if w <= 960.0 { 2 } else { 3 });
        if rest > 0 {
            y = self.place(text, main, &rows, y + SECTION - GAP);
        }
        self.h = (y - GAP + if narrow { 24.0 } else { 30.0 }).ceil();
    }

    /// Places the tiles from `at` on in `rows`, all of a row as tall as its tallest shut one;
    /// returns where the next thing goes.
    fn place(&mut self, text: &Text, at: usize, rows: &[usize], top: f32) -> f32 {
        let pad = parts::page_pad(self.w);
        let cw = (self.w - 2.0 * pad).max(40.0);
        let (mut i, mut y) = (at, top);
        for &n in rows {
            let tw = (cw - GAP * (n - 1) as f32) / n as f32;
            let tiles = &mut self.tiles[i..i + n];
            let hs: Vec<f32> = tiles.iter_mut().map(|t| t.measure(text, tw)).collect();
            // One showing its details grows alone.
            let shut = hs.iter().zip(&*tiles).filter(|(_, t)| !t.open).fold(0.0, |a: f32, (h, _)| a.max(*h));
            for (k, (t, h)) in tiles.iter_mut().zip(&hs).enumerate() {
                t.r = (pad + k as f32 * (tw + GAP), y, tw, shut.max(if t.open { *h } else { 0.0 }));
            }
            i += n;
            y += hs.into_iter().fold(0.0, f32::max) + GAP;
        }
        y
    }

    /// Where process `k` of section `s` is.
    pub fn proc_rect(&self, s: usize, k: usize) -> Option<R> {
        let sec = self.sections.get(s).filter(|sec| k < sec.rows.len())?;
        let pad = parts::page_pad(self.w);
        let h = theme::line(ROW_H);
        Some((pad - ROW_PAD, sec.top + SECTION_HEAD + k as f32 * h, self.w - 2.0 * pad + 2.0 * ROW_PAD, h))
    }

    /// Where the head's graph is.
    pub fn head_graph(&self) -> R {
        let r = self.head.rect(0.0);
        // In plain greys it stands beside the texts.
        if lite_ui::tint::grey() { (r.0 + r.2 * 0.36, r.1, r.2 * 0.64, r.3) } else { r }
    }

    /// The areas to paint again after `old`, both laid out; `None`: everything.
    pub fn changed(&self, old: &Page, moved: impl Fn(Sid) -> bool) -> Option<Vec<R>> {
        let shape = |p: &Page| (p.h, p.head.h, p.tiles.len(), p.sections.len());
        if shape(self) != shape(old) {
            return None;
        }
        // The graph under the head's texts has a new sample every time.
        let mut out = vec![self.head.rect(0.0)];
        for (a, b) in self.tiles.iter().zip(&old.tiles) {
            if !a.changed(b, &moved, &mut out) {
                out.push(a.r);
            }
        }
        for (i, (a, b)) in self.sections.iter().zip(&old.sections).enumerate() {
            for (k, p) in a.rows.iter().enumerate() {
                if b.rows.get(k) != Some(p) {
                    out.extend(self.proc_rect(i, k));
                }
            }
        }
        Some(out)
    }
}

/// Which part of the page is under the pointer.
pub struct Hover<F: Fn(u8) -> f32, G: Fn(u8) -> f32, P: Fn(u8, u8) -> f32> {
    pub tile: F,
    /// The arrow, or the sensors button.
    pub open: G,
    pub proc: P,
}

/// The sample under the pointer: in the head's graph or in one of a tile.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Spot {
    /// `None`: the head's.
    pub at: Option<(usize, usize)>,
    pub sample: usize,
}

/// Paints the page from `top` on.
#[allow(clippy::too_many_arguments)]
pub fn paint<F: Fn(u8) -> f32, G: Fn(u8) -> f32, P: Fn(u8, u8) -> f32>(cv: &mut Canvas, text: &mut Text, p: &Page, top: f32, series: &[chart::Series], hover: &Hover<F, G, P>, spot: Option<Spot>, l: Locale) {
    let top = top.round();
    let cpu = &series[Sid::Cpu as usize];
    p.head.paint_chart(cv, text, top, cpu, 100.0, SLOTS, |_| 0.0);
    let e = p.head.extra;
    chart::cores(cv, (e.0, e.1 + top + CORES_TOP, e.2, chart::CORES_H), p.cores.iter().copied());
    cv.shifted(0.0, top, |cv| {
        for (i, t) in p.tiles.iter().enumerate() {
            let cross = spot.and_then(|s| s.at.filter(|(k, _)| *k == i).map(|(_, item)| (item, s.sample)));
            paint_tile(cv, text, t, series, (hover.tile)(i as u8), (hover.open)(i as u8), cross, p.w <= chrome::NARROW);
        }
        let pad = parts::page_pad(p.w);
        for (i, s) in p.sections.iter().enumerate() {
            media::heading(cv, text, pad, baseline(s.top, 27.5, media::HEADING), &s.title, p.w - 2.0 * pad);
            for (k, row) in s.rows.iter().enumerate() {
                if let Some(r) = p.proc_rect(i, k) {
                    paint_proc(cv, text, r, row, p.w, (hover.proc)(i as u8, k as u8));
                }
            }
        }
        if let Some(s) = spot {
            paint_spot(cv, text, p, series, s, l);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn paint_tile(cv: &mut Canvas, text: &mut Text, t: &Tile, series: &[chart::Series], over: f32, arrow: f32, cross: Option<(usize, usize)>, narrow: bool) {
    let r = t.r;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    parts::tile(cv, r);
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let room = if t.arrow().is_some() { ICON - 8.0 } else { 0.0 };
    parts::tile_title(cv, text, (r.0, r.1, r.2 - room, r.3), &t.title);
    if let Some(a) = t.arrow() {
        access::add(cv, a, || Info::button(i18n::t("lite.monitor.details")).on(t.open));
        let _q = access::quiet(cv);
        // It shows under the pointer; always where there is none, and while open.
        let k = if narrow || t.open { 1.0 } else { over.max(arrow) };
        if k > 0.01 {
            let icon = if t.open { "ui/chevron-up" } else { "ui/chevron-down" };
            IconButton::new(icon).size(16.0).color(lite_ui::color::fade(muted, k)).paint(cv, a, arrow);
        }
    }
    for (i, it) in t.items.iter().enumerate() {
        let ir = t.item_rect(i);
        if !cv.visible(ir.0 - 10.0, ir.1 - 2.0, ir.2 + 20.0, ir.3 + 4.0) {
            continue;
        }
        match it {
            Item::Ring { frac, tone, figure, small, pairs } => {
                parts::ring_toned(cv, text, (ir.0, ir.1, parts::RING, parts::RING), *frac, *tone, figure, small);
                let row = theme::line(parts::PAIR_ROW);
                let list: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                let x = ir.0 + parts::RING + RING_GAP;
                let y = ir.1 + (ir.3 - (list.len() as f32 * row - 5.0)) / 2.0;
                parts::pairs(cv, text, x, y, ir.0 + ir.2 - x, parts::PAIR_ROW, &list);
            }
            Item::Meter { label, frac, tone, value } => parts::meter_row(cv, text, ir, label, *frac, *tone, value),
            Item::Line(list) => {
                let list: Vec<(&str, &str)> = list.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                parts::pairs_line(cv, text, ir.0, ir.1, ir.2, &list);
            }
            Item::Graph { series: s, max, .. } => {
                let s = &series[*s as usize];
                chart::sparkline(cv, ir, s, *max, SLOTS, cross.filter(|(k, _)| *k == i).map(|(_, j)| j));
            }
            Item::Bar { frac, tone } => chart::meter(cv, ir, *frac, *tone),
            Item::Sub(s) => _ = text.draw_fit(cv, s, ir.0, baseline(ir.1, ir.3, 14.0), 14.0, Weight::Regular, muted, ir.2),
            Item::Row { label, value, tone } => {
                let at = baseline(ir.1, theme::line(LINE), 14.0);
                let vx = text.draw_right(cv, value, ir.0 + ir.2, at, 14.0, Weight::Medium, chart::tone_color(*tone, fg));
                text.draw_fit(cv, label, ir.0, at, 14.0, Weight::Regular, muted, (vx - ir.0 - 14.0).max(10.0));
            }
            Item::Note(s, lines) => {
                let step = theme::line(NOTE_LINE);
                for (k, &(a, b)) in lines.iter().enumerate() {
                    if let Some(line) = s.get(a..b) {
                        text.draw(cv, line, ir.0, baseline(ir.1 + k as f32 * step, step, NOTE), NOTE, Weight::Regular, muted);
                    }
                }
            }
            Item::More(label) => {
                if let Some(b) = t.sensors(text) {
                    access::add(cv, b, || Info::button(label).on(t.open));
                    let _q = access::quiet(cv);
                    data::row_hover(cv, b, arrow);
                    let ink = th.accent_ink();
                    let icon = if t.open { "ui/chevron-up" } else { "ui/chevron-down" };
                    lite_ui::icon::draw(cv, icon, b.0 + 18.0, b.1 + b.3 / 2.0, 14.0, ink);
                    text.draw_fit(cv, label, b.0 + 32.0, baseline(b.1, b.3, 14.0), 14.0, Weight::Medium, ink, b.2 - 36.0);
                }
            }
        }
    }
}

fn paint_proc(cv: &mut Canvas, text: &mut Text, r: R, p: &Proc, w: f32, hover: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let narrow = w <= chrome::NARROW;
    data::row_ground(cv, r, false, hover);
    let x = r.0 + ROW_PAD;
    parts::letter(cv, text, (x, r.1 + (r.3 - LETTER) / 2.0, LETTER, LETTER), &model::letter(&p.name));
    let col = if narrow { COL_W_NARROW } else { COL_W };
    let mut right = r.0 + r.2 - ROW_PAD;
    if !narrow {
        parts::row_note(cv, text, r, right, &p.mem);
        right -= col + COL_GAP;
    }
    parts::row_figure(cv, text, r, right, &p.cpu);
    right -= col + COL_GAP;
    if !narrow {
        chart::meter(cv, (right - BAR_W, r.1 + (r.3 - chart::METER_H) / 2.0, BAR_W, chart::METER_H), p.frac, Tone::Normal);
        right -= BAR_W + COL_GAP;
    }
    let tx = x + LETTER + COL_GAP;
    named(cv, text, r, tx, right - tx, &p.name, &p.small, p.ai, false);
}

/// The name of a process in its row, a small line under it, and the kind of a local AI
/// beside it.
#[allow(clippy::too_many_arguments)]
pub fn named(cv: &mut Canvas, text: &mut Text, r: R, x: f32, room: f32, name: &str, small: &str, ai: Option<&str>, on: bool) {
    let badge = ai.map_or(0.0, |a| feedback::badge_width(text, a) + 8.0);
    let room = room.max(20.0);
    parts::row_text(cv, text, r, x, (room - badge).max(20.0), name, small, on);
    if let Some(a) = ai {
        let end = x + text.width(name, 14.0, Weight::Medium).min((room - badge).max(20.0));
        let cy = r.1 + r.3 / 2.0 - if small.is_empty() { 0.0 } else { theme::line(LINE) / 2.0 };
        feedback::badge(cv, text, end + badge, cy, a, BadgeTone::Accent);
    }
}

/// The hairline and the readout of the sample under the pointer.
fn paint_spot(cv: &mut Canvas, text: &mut Text, p: &Page, series: &[chart::Series], s: Spot, l: Locale) {
    let Some((r, sid, also, fmt)) = graph(p, s.at) else { return };
    let one = &series[sid as usize];
    let Some(v) = one.get(s.sample) else { return };
    let mut label = fmt.format(v, l);
    // Down and up in one readout, whichever graph it is.
    if let Some(o) = also.and_then(|a| series[a as usize].get(s.sample)) {
        let (down, up) = if matches!(sid, Sid::NetRx | Sid::DiskRead) { (v, o) } else { (o, v) };
        label = format!("↓ {}  ↑ {}", fmt.format(down, l), fmt.format(up, l));
    }
    let x = chart::point_x(r, SLOTS, one.len(), s.sample);
    if s.at.is_none() {
        chart::cross(cv, r, one, SLOTS, s.sample);
    }
    let mut tip = chart::tip_rect(text, r, x, &label);
    tip.0 = tip.0.clamp(8.0, (p.w - 8.0 - tip.2).max(8.0));
    // Over the head's graph there is the window's top.
    if s.at.is_none() {
        tip.1 = r.1 + lite_ui::top::H + 6.0;
    }
    chart::tip(cv, text, tip, &label);
}

/// A graph of the page: where it is and what it shows.
pub fn graph(p: &Page, at: Option<(usize, usize)>) -> Option<(R, Sid, Option<Sid>, Fmt)> {
    let Some((tile, item)) = at else { return Some((p.head_graph(), Sid::Cpu, None, Fmt::Percent)) };
    let t = p.tiles.get(tile)?;
    match t.items.get(item)? {
        Item::Graph { series, also, fmt, .. } => Some((t.item_rect(item), *series, *also, *fmt)),
        _ => None,
    }
}

/// What to paint again when the readout of a graph comes or goes.
pub fn spot_area(p: &Page, at: Option<(usize, usize)>) -> Option<R> {
    let (r, ..) = graph(p, at)?;
    Some(if at.is_none() { p.head.rect(0.0) } else { (r.0 - 110.0, r.1 - 24.0, r.2 + 220.0, r.3 + 26.0) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_share_their_rows() {
        assert_eq!(rows_of(3, 3), [3]);
        assert_eq!(rows_of(4, 3), [2, 2]);
        assert_eq!(rows_of(5, 3), [3, 2]);
        assert_eq!(rows_of(2, 2), [2]);
        assert!(rows_of(0, 3).is_empty());
    }

    #[test]
    fn a_reading_fills_the_page() {
        let mut s = sampler::Sampler::default();
        s.read(sampler::Scope::ALL);
        std::thread::sleep(sampler::BASELINE + std::time::Duration::from_millis(50));
        let Some(d) = s.read(sampler::Scope::ALL) else { return };
        let text = Text::new();
        let l = Locale::of("en");
        for w in [390.0, 960.0, 1180.0] {
            let mut p = Page::default();
            build(&mut p, &d, |_| true, l);
            p.layout(&text, w);
            assert!(p.h > p.head.h);
            for (i, a) in p.tiles.iter().enumerate() {
                assert!(a.r.0 >= 20.0 && a.r.0 + a.r.2 <= w - 19.0, "{:?} at {w}", a.kind);
                for (k, _) in a.items.iter().enumerate() {
                    let r = a.item_rect(k);
                    assert!(r.1 + r.3 <= a.r.1 + a.r.3 + 0.5, "item {k} of {:?} at {w}", a.kind);
                }
                for b in &p.tiles[i + 1..] {
                    assert!(!lite_ui::geom::overlaps(a.r, b.r), "{:?} over {:?} at {w}", a.kind, b.kind);
                }
            }
        }
    }
}
