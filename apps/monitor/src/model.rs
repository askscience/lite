//! The window's pure helpers (LiteAura's `web/model.js`): number formatting in
//! the user's language, process sorting, filtering and the process tree, and the
//! words for sensor categories, states and guard verdicts.

use std::cmp::Ordering;
use std::collections::HashMap;

use lite_monitor_core::procs::ProcInfo;
use lite_ui::i18n;

// ---------- Numbers ----------

/// How numbers are written in a language: decimal mark, group mark, and the
/// fewest digits before a group mark is used (CLDR's minimum grouping digits).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Locale {
    pub decimal: char,
    pub group: char,
    pub min_group: usize,
}

impl Locale {
    /// The conventions of a LiteAura language code.
    pub fn of(lang: &str) -> Locale {
        let decimal = match lang {
            "en" | "ga" | "mt" => '.',
            _ => ',',
        };
        let group = match lang {
            "en" | "ga" | "mt" => ',',
            "de" | "it" | "nl" | "da" | "el" | "es" | "hr" | "ro" | "sl" => '.',
            _ => '\u{a0}',
        };
        let min_group = if matches!(lang, "es" | "pl" | "pt") { 2 } else { 1 };
        Locale { decimal, group, min_group }
    }

    /// The active language's conventions.
    pub fn current() -> Locale {
        Locale::of(i18n::language())
    }
}

/// `v` with exactly `digits` decimals (LiteAura: `formatNumber`).
pub fn number(v: f64, digits: usize, l: Locale) -> String {
    if !v.is_finite() {
        return String::new();
    }
    // Halves round up, as Intl.NumberFormat does (Rust's format rounds to even).
    let scale = 10f64.powi(digits as i32);
    let s = format!("{:.*}", digits, (v.abs() * scale).round() / scale);
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let mut out = String::with_capacity(s.len() + 4);
    // "-0" reads as "0".
    if v < 0.0 && s.bytes().any(|b| b.is_ascii_digit() && b != b'0') {
        out.push('-');
    }
    let grouped = int.len() > 3 && int.len() >= 3 + l.min_group;
    for (i, c) in int.chars().enumerate() {
        if grouped && i > 0 && (int.len() - i) % 3 == 0 {
            out.push(l.group);
        }
        out.push(c);
    }
    if !frac.is_empty() {
        out.push(l.decimal);
        out.push_str(frac);
    }
    out
}

const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

/// Bytes as "1,2 GB".
pub fn bytes(b: f64, l: Locale) -> String {
    let mut v = if b.is_finite() { b.max(0.0) } else { 0.0 };
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    let digits = if i == 0 || v >= 100.0 { 0 } else { 1 };
    format!("{} {}", number(v, digits, l), UNITS[i])
}

/// Bytes per second as "3,4 MB/s".
pub fn rate(bps: f64, l: Locale) -> String {
    format!("{}/s", bytes(bps, l))
}

/// "42%", with one decimal under 10.
pub fn percent(v: f64, l: Locale) -> String {
    let digits = if v > 0.0 && v < 10.0 { 1 } else { 0 };
    format!("{}%", number(v, digits, l))
}

pub fn mhz(v: Option<f64>, l: Locale) -> String {
    match v {
        None => String::new(),
        Some(m) if m >= 1000.0 => format!("{} GHz", number(m / 1000.0, 2, l)),
        Some(m) => format!("{} MHz", number(m, 0, l)),
    }
}

/// A clock in as few digits as it is read with: "3,4 GHz".
pub fn clock(m: f64, l: Locale) -> String {
    if m >= 1000.0 { format!("{} GHz", number(m / 1000.0, 1, l)) } else { mhz(Some(m), l) }
}

/// A temperature where it is clear what it is: "58°".
pub fn degrees(c: f64, l: Locale) -> String {
    format!("{}°", number(c, 0, l))
}

pub fn temp(c: f64, l: Locale) -> String {
    format!("{} °C", number(c, 0, l))
}

/// Minutes as "1 h 05" or "42 min".
pub fn minutes(min: f64) -> String {
    if !min.is_finite() {
        return String::new();
    }
    let m = min.round() as i64;
    if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {:02}", m / 60, m % 60)
    }
}

/// Temperature tone thresholds (°C): warm from 80, hot from 90.
pub fn temp_tone(c: f64) -> lite_ui::chart::Tone {
    lite_ui::chart::tone(c as f32, 80.0, 90.0)
}

// ---------- Words ----------

pub fn category(cat: &str) -> &'static str {
    i18n::t(match cat {
        "cpu" => "plugin.monitor.temp.cpu",
        "gpu" => "plugin.monitor.temp.gpu",
        "storage" => "plugin.monitor.temp.storage",
        "battery" => "plugin.monitor.temp.battery",
        "skin" => "plugin.monitor.temp.skin",
        "board" => "plugin.monitor.temp.board",
        _ => "plugin.monitor.temp.misc",
    })
}

/// The core names unlabelled fans "Fan 1" and a card's fan "GPU".
pub fn fan_label(label: &str) -> String {
    if let Some(n) = label.strip_prefix("Fan ").filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
        return i18n::tf("plugin.monitor.fanN", &[("n", n)]);
    }
    if label == "GPU" {
        return i18n::t("plugin.monitor.fanGpu").to_string();
    }
    label.to_string()
}

pub fn battery_status(s: &str) -> &'static str {
    i18n::t(match s {
        "Charging" => "plugin.monitor.battery.charging",
        "Discharging" => "plugin.monitor.battery.discharging",
        "Full" => "plugin.monitor.battery.full",
        "Not charging" => "plugin.monitor.battery.notCharging",
        _ => "plugin.monitor.battery.unknown",
    })
}

pub fn state_label(s: &str) -> String {
    let key = match s {
        "running" => "plugin.monitor.stateName.running",
        "sleeping" => "plugin.monitor.stateName.sleeping",
        "waiting" => "plugin.monitor.stateName.waiting",
        "zombie" => "plugin.monitor.stateName.zombie",
        "stopped" => "plugin.monitor.stateName.stopped",
        "idle" => "plugin.monitor.stateName.idle",
        _ => return s.to_string(),
    };
    i18n::t(key).to_string()
}

/// Why a process cannot be ended. The core's `liteaura` verdict (LiteAura's
/// programs, Lite's shell, this app and the processes that run it) reads as
/// keeping the session alive: Lite has no words of its own for it.
pub fn protected_text(code: &str) -> &'static str {
    i18n::t(match code {
        "system" => "plugin.monitor.protected.system",
        "kernel" => "plugin.monitor.protected.kernel",
        "liteaura" | "session" => "plugin.monitor.protected.session",
        "root" => "plugin.monitor.protected.root",
        "other_user" => "plugin.monitor.protected.otherUser",
        "gone" => "plugin.monitor.protected.gone",
        _ => "plugin.monitor.protected.unknown",
    })
}

// ---------- Processes ----------

/// The letter that stands for a process: Lite's own programs by their second word.
pub fn letter(name: &str) -> String {
    lite_ui::parts::letter_of(name.strip_prefix("lite-").unwrap_or(name))
}

/// How long a process has run, from its start (in clock ticks after boot) and the uptime.
pub fn age(start: u64, ticks: f64, uptime: f64) -> String {
    minutes(((uptime - start as f64 / ticks.max(1.0)).max(0.0) / 60.0).floor())
}

/// Readings of each process's CPU the detail can draw.
pub const TRAIL: usize = 30;

/// The CPU of every process over the last readings, so that the graph of one that is
/// opened is there at once. About 150 bytes each.
#[derive(Default)]
pub struct Trails {
    all: HashMap<(i32, u64), Trail>,
    reading: u32,
}

struct Trail {
    cpu: [f32; TRAIL],
    /// Where the next one goes, and how many there are.
    at: u8,
    n: u8,
    seen: u32,
}

impl Trails {
    pub fn add(&mut self, all: &[ProcInfo]) {
        self.reading = self.reading.wrapping_add(1);
        for p in all {
            let t = self.all.entry((p.pid, p.start)).or_insert(Trail { cpu: [0.0; TRAIL], at: 0, n: 0, seen: 0 });
            t.cpu[t.at as usize] = p.cpu as f32;
            t.at = (t.at + 1) % TRAIL as u8;
            t.n = (t.n + 1).min(TRAIL as u8);
            t.seen = self.reading;
        }
        let now = self.reading;
        self.all.retain(|_, t| t.seen == now);
    }

    /// The readings of one, oldest first.
    pub fn of(&self, pid: i32, start: u64) -> impl Iterator<Item = f32> + '_ {
        self.all.get(&(pid, start)).into_iter().flat_map(|t| {
            let first = (t.at as usize + TRAIL - t.n as usize) % TRAIL;
            (0..t.n as usize).map(move |i| t.cpu[(first + i) % TRAIL])
        })
    }
}

/// The columns of the process list, also its sort keys.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Col {
    Name,
    User,
    Cpu,
    Mem,
    Pid,
}

impl Col {
    pub const ALL: [Col; 5] = [Col::Name, Col::User, Col::Cpu, Col::Mem, Col::Pid];

    pub fn key(self) -> &'static str {
        match self {
            Col::Name => "name",
            Col::User => "user",
            Col::Cpu => "cpu",
            Col::Mem => "mem",
            Col::Pid => "pid",
        }
    }

    pub fn parse(s: &str) -> Option<Col> {
        Col::ALL.into_iter().find(|c| c.key() == s)
    }

    pub fn label(self) -> &'static str {
        i18n::t(match self {
            Col::Name => "plugin.monitor.col.name",
            Col::User => "plugin.monitor.col.user",
            Col::Cpu => "plugin.monitor.col.cpu",
            Col::Mem => "plugin.monitor.card.memory",
            Col::Pid => "plugin.monitor.col.pid",
        })
    }

    /// Numbers sort high to low first, text A to Z (PID low to high).
    pub fn default_dir(self) -> i8 {
        match self {
            Col::Name | Col::User | Col::Pid => 1,
            Col::Cpu | Col::Mem => -1,
        }
    }
}

/// The list's order: a column and a direction (1 up, -1 down).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sort {
    pub col: Col,
    pub dir: i8,
}

impl Default for Sort {
    fn default() -> Sort {
        Sort { col: Col::Cpu, dir: -1 }
    }
}

impl Sort {
    /// A press on a column header: the same column turns around, another one
    /// starts in its own direction.
    pub fn press(self, col: Col) -> Sort {
        if self.col == col {
            Sort { col, dir: -self.dir }
        } else {
            Sort { col, dir: col.default_dir() }
        }
    }
}

/// Case-insensitive order without allocating.
fn cmp_ci(a: &str, b: &str) -> Ordering {
    a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
}

pub fn compare(a: &ProcInfo, b: &ProcInfo, s: Sort) -> Ordering {
    let by_f = |x: f64, y: f64| x.partial_cmp(&y).unwrap_or(Ordering::Equal);
    let r = match s.col {
        Col::Name => cmp_ci(&a.name, &b.name),
        Col::User => a.user.cmp(&b.user).then_with(|| cmp_ci(&a.name, &b.name)),
        Col::Mem => a.mem.cmp(&b.mem).then(a.gpu_mem.unwrap_or(0).cmp(&b.gpu_mem.unwrap_or(0))),
        Col::Pid => a.pid.cmp(&b.pid),
        Col::Cpu => by_f(a.cpu, b.cpu).then(a.mem.cmp(&b.mem)),
    };
    let r = if s.dir < 0 { r.reverse() } else { r };
    r.then(a.pid.cmp(&b.pid))
}

/// Whether `p` matches the (lowercase, trimmed) query: name, command, exact user
/// or exact PID.
pub fn matches(p: &ProcInfo, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    let contains = |s: &str| s.to_lowercase().contains(q);
    contains(&p.name) || contains(&p.cmd) || p.user.to_lowercase() == q || p.pid.to_string() == q
}

/// A row of the list: a process (index into the reading's processes) and its
/// depth in the tree.
pub type Row = (usize, u16);

/// The flat list: filtered then sorted.
pub fn flat_rows(all: &[ProcInfo], s: Sort, query: &str, out: &mut Vec<Row>) {
    let q = query.trim().to_lowercase();
    out.clear();
    out.extend((0..all.len()).filter(|&i| matches(&all[i], &q)).map(|i| (i, 0)));
    out.sort_by(|a, b| compare(&all[a.0], &all[b.0], s));
}

/// The process tree, flattened: children right under their parent, siblings in
/// `s` order. With a query, a match keeps its ancestors so it stays in context.
pub fn tree_rows(all: &[ProcInfo], s: Sort, query: &str, out: &mut Vec<Row>) {
    out.clear();
    let by_pid: HashMap<i32, usize> = all.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
    let q = query.trim().to_lowercase();
    let keep: Option<Vec<bool>> = (!q.is_empty()).then(|| {
        let mut keep = vec![false; all.len()];
        for (i, p) in all.iter().enumerate() {
            if !matches(p, &q) {
                continue;
            }
            let mut cur = Some(i);
            let mut guard = 0;
            while let Some(c) = cur {
                if keep[c] || guard >= 64 {
                    break;
                }
                keep[c] = true;
                guard += 1;
                cur = by_pid.get(&all[c].ppid).copied();
            }
        }
        keep
    });
    let kept = |i: usize| keep.as_ref().is_none_or(|k| k[i]);
    let mut kids: HashMap<i32, Vec<usize>> = HashMap::new();
    let mut roots = Vec::new();
    for (i, p) in all.iter().enumerate() {
        if !kept(i) {
            continue;
        }
        match by_pid.get(&p.ppid) {
            Some(&parent) if p.ppid != p.pid && kept(parent) => kids.entry(p.ppid).or_default().push(i),
            _ => roots.push(i),
        }
    }
    let mut seen = vec![false; all.len()];
    fn walk(all: &[ProcInfo], s: Sort, mut list: Vec<usize>, depth: u16, kids: &mut HashMap<i32, Vec<usize>>, seen: &mut [bool], out: &mut Vec<Row>) {
        list.sort_by(|&a, &b| compare(&all[a], &all[b], s));
        for i in list {
            if seen[i] {
                continue;
            }
            seen[i] = true;
            out.push((i, depth));
            if let Some(c) = kids.remove(&all[i].pid) {
                walk(all, s, c, depth.saturating_add(1), kids, seen, out);
            }
        }
    }
    walk(all, s, roots, 0, &mut kids, &mut seen, out);
    // A parent loop (a reparenting race between two readings) has no root: its
    // members are still listed.
    let orphans: Vec<usize> = (0..all.len()).filter(|&i| !seen[i] && kept(i)).collect();
    if !orphans.is_empty() {
        walk(all, s, orphans, 0, &mut kids, &mut seen, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, ppid: i32, name: &str, cpu: f64, mem: u64) -> ProcInfo {
        ProcInfo {
            pid,
            ppid,
            name: name.into(),
            cmd: format!("/usr/bin/{name}"),
            user: "eev".into(),
            uid: 1000,
            state: "sleeping".into(),
            cpu,
            mem,
            mem_pct: 0.0,
            threads: 1,
            start: 1,
            ai: None,
            gpu_mem: None,
            gpu_busy: None,
            protected: None,
            session: 0,
            exe: None,
            cpu_ticks: 0,
        }
    }

    #[test]
    fn numbers_in_languages() {
        let it = Locale::of("it");
        let en = Locale::of("en");
        assert_eq!(number(1234.5, 1, it), "1.234,5");
        assert_eq!(number(1234.5, 1, en), "1,234.5");
        assert_eq!(number(1234.0, 0, Locale::of("es")), "1234");
        assert_eq!(number(12345.0, 0, Locale::of("es")), "12.345");
        assert_eq!(number(12345.0, 0, Locale::of("fr")), "12\u{a0}345");
        assert_eq!(number(-0.01, 0, en), "0");
        assert_eq!(number(f64::NAN, 1, en), "");
        assert_eq!(bytes(0.0, it), "0 B");
        assert_eq!(bytes(1536.0, it), "1,5 KB");
        assert_eq!(bytes(150.0 * 1024.0 * 1024.0, en), "150 MB");
        assert_eq!(rate(2.0 * 1024.0 * 1024.0, en), "2.0 MB/s");
        assert_eq!(percent(5.25, it), "5,3%");
        assert_eq!(percent(0.0, it), "0%");
        assert_eq!(percent(42.4, it), "42%");
        assert_eq!(mhz(Some(1600.0), it), "1,60 GHz");
        assert_eq!(mhz(Some(800.0), it), "800 MHz");
        assert_eq!(mhz(None, it), "");
        assert_eq!(temp(54.6, it), "55 °C");
        assert_eq!(minutes(42.0), "42 min");
        assert_eq!(minutes(65.0), "1 h 05");
    }

    #[test]
    fn short_figures() {
        let it = Locale::of("it");
        assert_eq!(clock(3400.0, it), "3,4 GHz");
        assert_eq!(clock(650.0, it), "650 MHz");
        assert_eq!(degrees(57.6, it), "58°");
        assert_eq!(letter("lite-browser"), "B");
        assert_eq!(letter("sshd"), "S");
        assert_eq!(age(6_000, 100.0, 7_320.0), "2 h 01");
        assert_eq!(age(9_999_999, 100.0, 10.0), "0 min");
    }

    #[test]
    fn trails_follow_the_processes_there_are() {
        let mut t = Trails::default();
        for i in 0..TRAIL + 5 {
            t.add(&[p(1, 0, "a", i as f64, 0), p(2, 0, "b", 1.0, 0)]);
        }
        let a: Vec<f32> = t.of(1, 1).collect();
        assert_eq!((a.len(), a[0], a[TRAIL - 1]), (TRAIL, 5.0, (TRAIL + 4) as f32));
        t.add(&[p(1, 0, "a", 0.0, 0)]);
        assert_eq!(t.of(2, 1).count(), 0);
    }

    #[test]
    fn sorting_like_liteaura() {
        let all = vec![p(10, 1, "firefox", 5.0, 900), p(11, 1, "Code", 50.0, 300), p(12, 1, "bash", 0.0, 10)];
        let mut rows = Vec::new();
        flat_rows(&all, Sort::default(), "", &mut rows);
        assert_eq!(rows.iter().map(|r| all[r.0].pid).collect::<Vec<_>>(), [11, 10, 12]);
        flat_rows(&all, Sort { col: Col::Name, dir: 1 }, "", &mut rows);
        assert_eq!(rows.iter().map(|r| all[r.0].pid).collect::<Vec<_>>(), [12, 11, 10]);
        flat_rows(&all, Sort { col: Col::Mem, dir: -1 }, "", &mut rows);
        assert_eq!(all[rows[0].0].pid, 10);
        flat_rows(&all, Sort::default(), "FIRE", &mut rows);
        assert_eq!(rows.len(), 1);
        flat_rows(&all, Sort::default(), "12", &mut rows);
        assert_eq!(all[rows[0].0].name, "bash");
        flat_rows(&all, Sort::default(), "eev", &mut rows);
        assert_eq!(rows.len(), 3);
        assert_eq!(Sort::default().press(Col::Cpu), Sort { col: Col::Cpu, dir: 1 });
        assert_eq!(Sort::default().press(Col::Name), Sort { col: Col::Name, dir: 1 });
        assert_eq!(Col::parse("mem"), Some(Col::Mem));
    }

    #[test]
    fn tree_keeps_parents_of_matches() {
        let all = vec![
            p(1, 0, "systemd", 0.0, 1),
            p(100, 1, "sway", 2.0, 50),
            p(200, 100, "foot", 1.0, 20),
            p(201, 200, "vim", 0.5, 5),
            p(300, 1, "cron", 0.0, 2),
            // A loop: neither has a root.
            p(400, 401, "a", 0.0, 1),
            p(401, 400, "b", 0.0, 1),
        ];
        let mut rows = Vec::new();
        tree_rows(&all, Sort::default(), "", &mut rows);
        let shown: Vec<(i32, u16)> = rows.iter().map(|r| (all[r.0].pid, r.1)).collect();
        assert_eq!(shown[..5], [(1, 0), (100, 1), (200, 2), (201, 3), (300, 1)]);
        assert_eq!(rows.len(), 7);
        tree_rows(&all, Sort::default(), "vim", &mut rows);
        let shown: Vec<(i32, u16)> = rows.iter().map(|r| (all[r.0].pid, r.1)).collect();
        assert_eq!(shown, [(1, 0), (100, 1), (200, 2), (201, 3)]);
    }
}
