//! The window's pure logic, without drawing: spans and clock times as text, the
//! weekday mask, the stopwatch state machine and the world clock's offsets. The
//! same rules as LiteAura's `web/model.js`, kept apart so they are unit tested.

use std::fmt::Write;

use chrono::{DateTime, Offset, Utc};
use chrono_tz::Tz;
use lite_clock_core::time::{EVERY_DAY, WEEKDAYS, WEEKEND};

/// "00" to "99" in one string, so two-digit numbers need no formatting.
const PAIRS: &str = "00010203040506070809101112131415161718192021222324252627282930313233343536373839\
40414243444546474849505152535455565758596061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";

/// `n` (0..=99) as two digits, without allocating.
pub fn two(n: u32) -> &'static str {
    let n = n.min(99) as usize;
    &PAIRS[n * 2..n * 2 + 2]
}

/// "1:05:09", "5:09", or with hundredths "05:09.42" (the stopwatch), written into
/// `out` (cleared first, its buffer kept).
pub fn format_span(out: &mut String, ms: i64, hundredths: bool, pad_minutes: bool) {
    out.clear();
    let v = ms.max(0);
    let total = if hundredths { v / 1000 } else { (v + 999) / 1000 };
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        let _ = write!(out, "{h}:{}", two(m as u32));
    } else if pad_minutes {
        out.push_str(two(m as u32));
    } else {
        let _ = write!(out, "{m}");
    }
    out.push(':');
    out.push_str(two(s as u32));
    if hundredths {
        out.push('.');
        out.push_str(two(((v % 1000) / 10) as u32));
    }
}

/// A span as a new string (for text built once, not every frame).
pub fn span(ms: i64) -> String {
    let mut s = String::new();
    format_span(&mut s, ms, false, false);
    s
}

/// Hours, minutes and seconds of a duration (the timer form).
pub fn split_span(ms: i64) -> (u32, u32, u32) {
    let total = ((ms.max(0) + 500) / 1000) as u32;
    (total / 3600, (total % 3600) / 60, total % 60)
}

/// "07:30".
pub fn clock_label(out: &mut String, hour: u32, minute: u32) {
    out.clear();
    out.push_str(two(hour));
    out.push(':');
    out.push_str(two(minute));
}

/// A span until an instant as (days, hours, minutes), minutes rounded up.
pub fn until_parts(ms: i64) -> (i64, i64, i64) {
    let total = (ms.max(0) + 59_999) / 60_000;
    (total / 1440, (total % 1440) / 60, total % 60)
}

/// How a repeat mask reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Repeat {
    Once,
    Daily,
    Weekdays,
    Weekends,
    Custom,
}

pub fn repeat_kind(mask: i64) -> Repeat {
    match mask & EVERY_DAY {
        0 => Repeat::Once,
        EVERY_DAY => Repeat::Daily,
        WEEKDAYS => Repeat::Weekdays,
        WEEKEND => Repeat::Weekends,
        _ => Repeat::Custom,
    }
}

/* ── Stopwatch ───────────────────────────────────────────────── */

/// The stopwatch: the start of the current run (epoch ms, while running), the
/// time banked before it, and the laps (cumulative times, oldest first). Reading
/// it needs no counter, so it survives the app being closed and opened again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stopwatch {
    pub started_at: Option<i64>,
    pub elapsed: i64,
    pub laps: Vec<i64>,
}

/// One lap row: number, its own time, the total at the lap, and whether it is
/// the fastest or slowest (marked from three laps on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lap {
    pub index: usize,
    pub split: i64,
    pub total: i64,
    pub best: bool,
    pub worst: bool,
}

const MAX_LAPS: usize = 999;

impl Stopwatch {
    pub fn elapsed(&self, now: i64) -> i64 {
        self.elapsed + self.started_at.map_or(0, |s| (now - s).max(0))
    }

    pub fn running(&self) -> bool {
        self.started_at.is_some()
    }

    pub fn start(&mut self, now: i64) {
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
    }

    pub fn pause(&mut self, now: i64) {
        if self.started_at.is_some() {
            self.elapsed = self.elapsed(now);
            self.started_at = None;
        }
    }

    pub fn lap(&mut self, now: i64) {
        let total = self.elapsed(now);
        if total > 0 {
            self.laps.push(total);
            if self.laps.len() > MAX_LAPS {
                self.laps.remove(0);
            }
        }
    }

    pub fn reset(&mut self) {
        *self = Stopwatch::default();
    }

    /// The time of the lap in progress.
    pub fn current_lap(&self, now: i64) -> i64 {
        self.elapsed(now) - self.laps.last().copied().unwrap_or(0)
    }

    /// Lap rows, newest first.
    pub fn lap_rows(&self) -> Vec<Lap> {
        let mut rows: Vec<Lap> = self
            .laps
            .iter()
            .enumerate()
            .map(|(i, &total)| Lap { index: i + 1, total, split: total - if i > 0 { self.laps[i - 1] } else { 0 }, best: false, worst: false })
            .collect();
        if rows.len() >= 3 {
            let min = rows.iter().map(|r| r.split).min().unwrap_or(0);
            let max = rows.iter().map(|r| r.split).max().unwrap_or(0);
            for r in &mut rows {
                r.best = r.split == min;
                r.worst = r.split == max;
            }
        }
        rows.reverse();
        rows
    }

    /// One line of text: `started elapsed lap lap ...` (`-` when paused).
    pub fn to_text(&self) -> String {
        let mut s = match self.started_at {
            Some(t) => t.to_string(),
            None => "-".to_string(),
        };
        let _ = write!(s, " {}", self.elapsed);
        for l in &self.laps {
            let _ = write!(s, " {l}");
        }
        s
    }

    /// Reads [`Stopwatch::to_text`]; anything unreadable is a fresh stopwatch.
    pub fn parse(s: &str) -> Stopwatch {
        let mut it = s.split_whitespace();
        let started_at = match it.next() {
            Some("-") | None => None,
            Some(v) => match v.parse::<i64>() {
                Ok(v) => Some(v),
                Err(_) => return Stopwatch::default(),
            },
        };
        let Some(Ok(elapsed)) = it.next().map(str::parse::<i64>) else {
            return Stopwatch::default();
        };
        let laps = it.filter_map(|v| v.parse::<i64>().ok()).filter(|&v| v > 0).collect();
        Stopwatch { started_at, elapsed: elapsed.max(0), laps }
    }
}

/* ── World clock ─────────────────────────────────────────────── */

/// Seconds east of UTC in `tz` at `now`.
pub fn zone_offset(tz: Tz, now: DateTime<Utc>) -> i32 {
    now.with_timezone(&tz).offset().fix().local_minus_utc()
}

/// The calendar day in `tz` against this machine's: -1, 0 or 1.
pub fn day_shift(tz: Tz, now: DateTime<Utc>) -> i32 {
    let there = now.with_timezone(&tz).date_naive();
    let here = now.with_timezone(&chrono::Local).date_naive();
    match there.cmp(&here) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// Built-in timer presets, in minutes.
pub const BUILTIN_PRESETS: [i64; 7] = [1, 3, 5, 10, 15, 30, 60];

/// Snooze lengths the alarm editor offers, in minutes.
pub const SNOOZE_CHOICES: [i64; 5] = [5, 10, 15, 20, 30];

#[cfg(test)]
mod tests {
    use super::*;

    fn f(ms: i64, h: bool, p: bool) -> String {
        let mut s = String::from("junk");
        format_span(&mut s, ms, h, p);
        s
    }

    #[test]
    fn spans() {
        assert_eq!(f(0, false, false), "0:00");
        assert_eq!(f(1, false, false), "0:01");
        assert_eq!(f(309_000, false, false), "5:09");
        assert_eq!(f(3_909_000, false, false), "1:05:09");
        assert_eq!(f(309_420, true, true), "05:09.42");
        assert_eq!(f(-5, true, true), "00:00.00");
        assert_eq!(split_span(3_909_000), (1, 5, 9));
        assert_eq!(two(7), "07");
        assert_eq!(two(99), "99");
    }

    #[test]
    fn until_and_repeat() {
        assert_eq!(until_parts(60_000), (0, 0, 1));
        assert_eq!(until_parts(61_000), (0, 0, 2));
        assert_eq!(until_parts(25 * 3_600_000), (1, 1, 0));
        assert_eq!(repeat_kind(0), Repeat::Once);
        assert_eq!(repeat_kind(EVERY_DAY), Repeat::Daily);
        assert_eq!(repeat_kind(WEEKDAYS), Repeat::Weekdays);
        assert_eq!(repeat_kind(WEEKEND), Repeat::Weekends);
        assert_eq!(repeat_kind(0b101), Repeat::Custom);
    }

    #[test]
    fn stopwatch_runs_and_laps() {
        let mut sw = Stopwatch::default();
        sw.start(1000);
        assert!(sw.running());
        assert_eq!(sw.elapsed(1500), 500);
        sw.lap(1500);
        sw.lap(1700);
        sw.lap(2600);
        sw.pause(3000);
        assert_eq!(sw.elapsed(9999), 2000);
        assert_eq!(sw.current_lap(9999), 400);
        let rows = sw.lap_rows();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].index, 3);
        assert_eq!(rows[0].split, 900);
        assert!(rows[0].worst && rows[1].best);
        let back = Stopwatch::parse(&sw.to_text());
        assert_eq!(back, sw);
        sw.start(5000);
        assert_eq!(Stopwatch::parse(&sw.to_text()), sw);
        assert_eq!(Stopwatch::parse("garbage"), Stopwatch::default());
        sw.reset();
        assert_eq!(sw, Stopwatch::default());
    }

    #[test]
    fn zone_offsets() {
        use chrono::TimeZone;
        let when = Utc.with_ymd_and_hms(2026, 12, 5, 12, 0, 0).unwrap();
        assert_eq!(zone_offset(chrono_tz::Asia::Kathmandu, when), 5 * 3600 + 45 * 60);
        assert_eq!(zone_offset(chrono_tz::Europe::Rome, when), 3600);
    }
}
