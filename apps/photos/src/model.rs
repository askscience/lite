//! The window's pure logic (LiteAura's `web/model.js`): grouping a listing
//! into years, months or days, laying the groups out as rows of a virtual
//! grid, finding the rows in view, and formatting dates and EXIF values.
//!
//! A listing row's `taken_ts` is the wall-clock time the photo was taken,
//! encoded as if it were UTC: the UTC fields give back what the camera's
//! clock said.

use chrono::{DateTime, Datelike, NaiveDateTime};
use lite_photos_core::store::{Item, Row};
use lite_ui::i18n;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Level {
    Year,
    Month,
    Day,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Year, Level::Month, Level::Day];

    pub fn id(self) -> &'static str {
        match self {
            Level::Year => "year",
            Level::Month => "month",
            Level::Day => "day",
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        Level::ALL.into_iter().find(|l| l.id() == s)
    }

    /// The next level when zooming in (+1, towards days) or out (-1).
    pub fn step(self, dir: i32) -> Level {
        let i = Level::ALL.iter().position(|l| *l == self).unwrap_or(2) as i32;
        Level::ALL[(i + dir).clamp(0, 2) as usize]
    }

    /// The cell size aimed at (LiteAura's `targetCell`).
    pub fn target(self, phone: bool) -> f32 {
        match (self, phone) {
            (Level::Year, false) => 72.0,
            (Level::Year, true) => 56.0,
            (Level::Month, false) => 112.0,
            (Level::Month, true) => 84.0,
            (Level::Day, false) => 156.0,
            (Level::Day, true) => 110.0,
        }
    }
}

/// The wall-clock date and time of a timestamp.
pub fn wall(ts: i64) -> NaiveDateTime {
    DateTime::from_timestamp(ts, 0).unwrap_or_default().naive_utc()
}

/// The group key of a timestamp: `2025`, `202507` or `20250715`.
pub fn group_key(ts: i64, level: Level) -> i64 {
    let d = wall(ts).date();
    match level {
        Level::Year => d.year() as i64,
        Level::Month => d.year() as i64 * 100 + d.month() as i64,
        Level::Day => (d.year() as i64 * 100 + d.month() as i64) * 100 + d.day() as i64,
    }
}

/// Consecutive items with the same key (the listing is sorted).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    /// 0: no header (one group for a whole listing without dates).
    pub key: i64,
    pub start: usize,
    pub end: usize,
}

pub fn group(rows: &[Row], level: Option<Level>) -> Vec<Group> {
    if rows.is_empty() {
        return Vec::new();
    }
    let Some(level) = level else { return vec![Group { key: 0, start: 0, end: rows.len() }] };
    let mut out: Vec<Group> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let k = group_key(r.taken_ts, level);
        match out.last_mut() {
            Some(g) if g.key == k => g.end = i + 1,
            _ => out.push(Group { key: k, start: i, end: i + 1 }),
        }
    }
    out
}

/// Columns for a width (LiteAura's `columnsFor`).
pub fn columns_for(width: f32, target: f32, min: usize) -> usize {
    if width <= 0.0 {
        return min;
    }
    ((width / target).round() as usize).max(min)
}

/// A row of the virtual grid: a group's header, or up to `cols` cells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridRow {
    pub header: bool,
    pub top: f32,
    pub height: f32,
    pub group: usize,
    /// Item indices (end exclusive).
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Grid {
    pub rows: Vec<GridRow>,
    pub height: f32,
    pub cell: f32,
    pub cols: usize,
    pub gap: f32,
}

pub const HEADER: f32 = 44.0;

/// LiteAura's `layoutRows`.
pub fn layout_rows(groups: &[Group], width: f32, cols: usize, gap: f32) -> Grid {
    let cols = cols.max(1);
    let cell = ((width - gap * (cols as f32 - 1.0)) / cols as f32).max(1.0).floor();
    let mut rows = Vec::new();
    let mut top = 0.0;
    for (gi, g) in groups.iter().enumerate() {
        if g.key != 0 {
            rows.push(GridRow { header: true, top, height: HEADER, group: gi, start: g.start, end: g.end });
            top += HEADER;
        }
        let mut i = g.start;
        while i < g.end {
            let end = (i + cols).min(g.end);
            rows.push(GridRow { header: false, top, height: cell + gap, group: gi, start: i, end });
            top += cell + gap;
            i = end;
        }
    }
    Grid { rows, height: top, cell, cols, gap }
}

/// Index of the first row whose bottom is below `y` (binary search).
pub fn first_row_at(rows: &[GridRow], y: f32) -> usize {
    rows.partition_point(|r| r.top + r.height <= y)
}

/// The row holding an item.
pub fn row_of_item(rows: &[GridRow], index: usize) -> Option<&GridRow> {
    // Starts never go down: the rows after the one sought all start later.
    let after = rows.partition_point(|r| r.start <= index);
    rows[..after].iter().rev().find(|r| !r.header && index >= r.start && index < r.end)
}

/// Item indices between two (inclusive), for a shift click.
pub fn range(a: usize, b: usize) -> std::ops::RangeInclusive<usize> {
    a.min(b)..=a.max(b)
}

// ---------- labels ----------

fn nth(key: &'static str, i: usize) -> String {
    i18n::t(key).split(',').nth(i).unwrap_or("").trim().to_string()
}

/// "Thu Dec 3 2026" in the window's language.
pub fn day_label(d: chrono::NaiveDate) -> String {
    let s = i18n::tf(
        "plugin.photos.date.date",
        &[("weekday", &nth("plugin.photos.date.weekdays", d.weekday().num_days_from_monday() as usize)), ("month", &nth("plugin.photos.date.months", d.month0() as usize)), ("day", &d.day().to_string())],
    );
    format!("{s} {}", d.year())
}

/// "Dec 2026".
pub fn month_label(d: chrono::NaiveDate) -> String {
    format!("{} {}", nth("plugin.photos.date.months", d.month0() as usize), d.year())
}

/// A group header (LiteAura's `groupLabel`).
pub fn group_label(key: i64, ts: i64) -> String {
    let d = wall(ts).date();
    match key {
        0..=9999 => key.to_string(),
        10000..=999999 => month_label(d),
        _ => day_label(d),
    }
}

/// The viewer's title and the info panel's Taken: the day, and the time.
pub fn taken_label(ts: i64, time: bool) -> String {
    let dt = wall(ts);
    if time {
        format!("{} {}", day_label(dt.date()), dt.format("%H:%M"))
    } else {
        day_label(dt.date())
    }
}

/// `h:mm:ss` or `m:ss`.
pub fn format_duration(seconds: i64) -> String {
    let s = seconds.max(0);
    let (h, m, ss) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{ss:02}")
    } else {
        format!("{m}:{ss:02}")
    }
}

/// Bytes as `2.4 MB`.
pub fn format_bytes(n: i64) -> String {
    if n < 1024 {
        return format!("{} B", n.max(0));
    }
    let units = ["KB", "MB", "GB", "TB"];
    let mut x = n as f64 / 1024.0;
    let mut u = 0;
    while x >= 1024.0 && u < units.len() - 1 {
        x /= 1024.0;
        u += 1;
    }
    if x >= 10.0 {
        format!("{} {}", x.round(), units[u])
    } else {
        format!("{x:.1} {}", units[u])
    }
}

/// `f/1.8 · 1/250 s · ISO 100 · 26 mm`.
pub fn exposure_line(it: &Item) -> String {
    let mut parts = Vec::new();
    if let Some(f) = it.f_number.filter(|f| *f > 0.0) {
        let s = if f < 10.0 { format!("{f:.1}") } else { format!("{f:.0}") };
        parts.push(format!("f/{}", s.strip_suffix(".0").unwrap_or(&s)));
    }
    if !it.exposure.is_empty() {
        parts.push(format!("{} s", it.exposure));
    }
    if let Some(iso) = it.iso.filter(|i| *i > 0) {
        parts.push(format!("ISO {iso}"));
    }
    if let Some(mm) = it.focal_mm.filter(|m| *m > 0.0) {
        parts.push(format!("{} mm", mm.round()));
    }
    parts.join(" · ")
}

pub fn format_coords(lat: f64, lon: f64) -> String {
    format!("{lat:.5}, {lon:.5}")
}

/// `12.2 MP`, empty when unknown.
pub fn megapixels(w: i64, h: i64) -> String {
    if w <= 0 || h <= 0 {
        return String::new();
    }
    let mp = (w * h) as f64 / 1e6;
    if mp >= 10.0 {
        format!("{} MP", mp.round())
    } else {
        format!("{mp:.1} MP")
    }
}

/// The info panel's rows (LiteAura's `renderInfo`), label and value.
pub fn info_rows(it: &Item, home: &std::path::Path, albums: &[String]) -> Vec<(String, String)> {
    let tr = |k: &'static str| i18n::t(k).to_string();
    let mut rows = Vec::new();
    let ts = lite_photos_core::meta::wall_ts(&it.taken_at).unwrap_or(0);
    rows.push((tr("plugin.photos.info.taken"), taken_label(ts, true)));
    match it.date_source.as_str() {
        "name" => rows.push((String::new(), tr("plugin.photos.info.dateFromName"))),
        "file" => rows.push((String::new(), tr("plugin.photos.info.dateFromFile"))),
        _ => {}
    }
    let place: Vec<&str> = [it.place_name.as_str(), it.place_region.as_str(), it.place_country.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
    if !place.is_empty() {
        rows.push((tr("plugin.photos.info.place"), place.join(", ")));
    } else if let (Some(lat), Some(lon)) = (it.lat, it.lon) {
        rows.push((tr("plugin.photos.info.place"), format_coords(lat, lon)));
    }
    let cam = it.camera();
    if !cam.is_empty() {
        rows.push((tr("plugin.photos.info.camera"), cam));
    }
    if !it.lens.is_empty() {
        rows.push((tr("plugin.photos.info.lens"), it.lens.clone()));
    }
    let exp = exposure_line(it);
    if !exp.is_empty() {
        rows.push((tr("plugin.photos.info.exposure"), exp));
    }
    let (w, h) = it.shown_size();
    if w > 0 && h > 0 {
        let mp = megapixels(w, h);
        let mp = if mp.is_empty() { String::new() } else { format!(" · {mp}") };
        rows.push((tr("plugin.photos.info.size"), format!("{w} × {h}{mp} · {}", format_bytes(it.size))));
    }
    if it.is_video() && it.duration_ms > 0 {
        rows.push((tr("plugin.photos.info.duration"), format_duration(it.duration_ms / 1000)));
    }
    // The folder and the name on lines of their own: a path has no spaces to wrap at.
    let shown = lite_photos_core::paths::display(home, std::path::Path::new(&it.path));
    let file = match shown.rsplit_once('/') {
        Some((dir, name)) if !dir.is_empty() => format!("{dir}/\n{name}"),
        _ => shown,
    };
    rows.push((tr("plugin.photos.info.file"), file));
    if !albums.is_empty() {
        rows.push((tr("plugin.photos.info.albums"), albums.join(", ")));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(ts: i64) -> Row {
        Row { id: ts, taken_ts: ts, video: false, favorite: false, seconds: 0 }
    }

    fn ts(s: &str) -> i64 {
        lite_photos_core::meta::wall_ts(s).unwrap()
    }

    #[test]
    fn groups_follow_the_level() {
        let rows = vec![row(ts("2025-07-15 10:00:00")), row(ts("2025-07-15 08:00:00")), row(ts("2025-07-02 09:00:00")), row(ts("2024-12-31 23:00:00"))];
        let days = group(&rows, Some(Level::Day));
        assert_eq!(days.len(), 3);
        assert_eq!((days[0].key, days[0].start, days[0].end), (20250715, 0, 2));
        let months = group(&rows, Some(Level::Month));
        assert_eq!(months.iter().map(|g| g.key).collect::<Vec<_>>(), [202507, 202412]);
        let years = group(&rows, Some(Level::Year));
        assert_eq!(years.len(), 2);
        let none = group(&rows, None);
        assert_eq!(none, [Group { key: 0, start: 0, end: 4 }]);
        assert_eq!(Level::Day.step(1), Level::Day);
        assert_eq!(Level::Day.step(-1), Level::Month);
        assert_eq!(Level::Year.step(-1), Level::Year);
    }

    #[test]
    fn rows_are_laid_out_and_found() {
        let groups = [Group { key: 20250715, start: 0, end: 5 }, Group { key: 20250714, start: 5, end: 6 }];
        let g = layout_rows(&groups, 300.0, 3, 3.0);
        assert_eq!(g.cell, 98.0);
        // header, 3 cells, 2 cells, header, 1 cell
        assert_eq!(g.rows.len(), 5);
        assert!(g.rows[0].header && !g.rows[1].header && g.rows[3].header);
        assert_eq!((g.rows[2].start, g.rows[2].end), (3, 5));
        assert_eq!(g.height, 44.0 * 2.0 + 101.0 * 3.0);
        assert_eq!(first_row_at(&g.rows, 0.0), 0);
        assert_eq!(first_row_at(&g.rows, 44.0), 1);
        assert_eq!(first_row_at(&g.rows, 146.0), 2);
        assert_eq!(first_row_at(&g.rows, 10_000.0), 5);
        assert_eq!(row_of_item(&g.rows, 4).map(|r| r.start), Some(3));
        assert_eq!(row_of_item(&g.rows, 5).map(|r| r.top), Some(44.0 * 2.0 + 202.0));
        assert_eq!(columns_for(1000.0, 156.0, 2), 6);
        assert_eq!(columns_for(100.0, 156.0, 3), 3);
    }

    #[test]
    fn values_are_formatted() {
        assert_eq!(format_duration(75), "1:15");
        assert_eq!(format_duration(3725), "1:02:05");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2_516_582), "2.4 MB");
        assert_eq!(format_bytes(25_165_824), "24 MB");
        assert_eq!(megapixels(4000, 3000), "12 MP");
        assert_eq!(megapixels(1920, 1080), "2.1 MP");
        assert_eq!(format_coords(41.890212, 12.492311), "41.89021, 12.49231");
        assert_eq!(range(5, 2), 2..=5);
        assert_eq!(group_key(ts("2026-12-03 10:00:00"), Level::Month), 202612);
    }
}
