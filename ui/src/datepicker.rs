//! A date picker: a month calendar in a card, with previous and next month, the
//! days in a 6 x 7 grid (Monday first), today marked and the chosen day filled, and
//! a row of shortcut buttons under it (the caller names them: Today, Tomorrow, Clear).
//!
//! Every word comes from the caller (its translations): the month's title, the
//! weekday names and the shortcut labels. The arrows are drawn by a caller
//! closure. Dates are [`Date`], a small calendar date with the month arithmetic
//! the picker needs, so lite-ui does not depend on a date library.
//!
//! ```ignore
//! let mut p = DatePicker::open(&text, chosen, today, field_rect, (w, h), vec!["Today".into(), "Clear".into()]);
//! p.title = format!("{} {}", month_names[p.month.month as usize - 1], p.month.year);
//! p.paint(cv, &mut text, &weekdays, |part| fx.get(part), |cv, x, y, next| arrow(cv, x, y, next));
//! for (r, part) in p.parts() { /* hit-test: Part::Prev, Next, Day(date), Shortcut(i) */ }
//! ```

use crate::access::{self, Info, Role};
use crate::canvas::{fill_circle, fill_ring, Canvas};
use crate::geom::{inside, R};
use crate::overlay;
use crate::text::{Metrics, Text, Weight};
use crate::theme;
use crate::widgets;

/// A calendar date (proleptic Gregorian). Orders by time.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Date {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    /// 1 to the month's length.
    pub day: u32,
}

impl Date {
    /// The date, when it exists.
    pub fn new(year: i32, month: u32, day: u32) -> Option<Date> {
        ((1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month)).then_some(Date { year, month, day })
    }

    /// Days since 1 January 1970 (negative before).
    pub fn to_days(self) -> i64 {
        // Howard Hinnant's days_from_civil.
        let (m, d) = (self.month as i64, self.day as i64);
        let y = self.year as i64 - (m <= 2) as i64;
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// The date `days` days after 1 January 1970.
    pub fn from_days(days: i64) -> Date {
        // Howard Hinnant's civil_from_days.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = (yoe + era * 400 + (month <= 2) as i64) as i32;
        Date { year, month, day }
    }

    /// `n` days later (earlier when negative).
    pub fn add_days(self, n: i64) -> Date {
        Date::from_days(self.to_days() + n)
    }

    /// The same day `n` months later (earlier when negative), cut to the end of a
    /// shorter month.
    pub fn add_months(self, n: i32) -> Date {
        let m = self.year * 12 + self.month as i32 - 1 + n;
        let (year, month) = (m.div_euclid(12), m.rem_euclid(12) as u32 + 1);
        Date { year, month, day: self.day.min(days_in_month(year, month)) }
    }

    /// The first day of its month.
    pub fn first_of_month(self) -> Date {
        Date { day: 1, ..self }
    }

    /// The day of the week: 0 for Monday to 6 for Sunday.
    pub fn weekday(self) -> u32 {
        // 1 January 1970 was a Thursday.
        (self.to_days() + 3).rem_euclid(7) as u32
    }
}

/// Days in `month` (1 to 12) of `year`.
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The picker's width.
pub const W: f32 = 260.0;
const HEAD: f32 = 40.0;
const DAY_H: f32 = 30.0;
const NAMES_H: f32 = 22.0;
const FOOT: f32 = 42.0;
/// The picker's height.
pub const H: f32 = HEAD + NAMES_H + 6.0 * DAY_H + FOOT + 8.0;

/// A part of the picker.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Part {
    Prev,
    Next,
    Day(Date),
    /// Shortcut button `n` of the footer.
    Shortcut(u8),
}

/// A month calendar.
#[derive(Clone, Debug)]
pub struct DatePicker {
    /// The first day of the month shown.
    pub month: Date,
    pub selected: Option<Date>,
    pub today: Date,
    pub rect: R,
    /// The month's title ("dic 2026"), set by the caller after each move.
    pub title: String,
    /// Footer labels.
    pub shortcuts: Vec<String>,
    /// Each footer button's x offset and width, sized to its label.
    spans: Vec<(f32, f32)>,
    /// The grid's first column: 0 for Monday (the default) to 6 for Sunday.
    pub first_weekday: u32,
}

/// Footer button offsets and widths: each gets its label's width plus padding and
/// an equal share of what is left; when the labels do not fit, they share the
/// width in proportion (and the button fits the label).
fn spans(text: &impl Metrics, labels: &[String]) -> Vec<(f32, f32)> {
    const GAP: f32 = 6.0;
    let n = labels.len();
    if n == 0 {
        return Vec::new();
    }
    let room = W - 16.0 - (n - 1) as f32 * GAP;
    let need: Vec<f32> = labels.iter().map(|l| text.width(l, 14.0, Weight::Medium) + 20.0).collect();
    let sum: f32 = need.iter().sum();
    let extra = (room - sum) / n as f32;
    let mut x = 0.0;
    need.iter()
        .map(|&w| {
            let w = if extra >= 0.0 { w + extra } else { w * room / sum };
            let span = (x, w);
            x += w + GAP;
            span
        })
        .collect()
}

impl DatePicker {
    /// A picker under (or over) `anchor`, inside a window of `bounds`. The footer
    /// buttons share the width in proportion to their labels (`text` measures them).
    pub fn open(text: &impl Metrics, selected: Option<Date>, today: Date, anchor: R, bounds: (f32, f32), shortcuts: Vec<String>) -> DatePicker {
        let rect = overlay::popover(anchor, W, H, bounds);
        let spans = spans(text, &shortcuts);
        DatePicker { month: selected.unwrap_or(today).first_of_month(), selected, today, rect, title: String::new(), shortcuts, spans, first_weekday: 0 }
    }

    /// Shows the month `delta` months away. Set `title` again after.
    pub fn step(&mut self, delta: i32) {
        self.month = self.month.add_months(delta).first_of_month();
    }

    /// The first day in the grid: the `first_weekday` on or before the 1st.
    fn grid_start(&self) -> Date {
        let back = (self.month.weekday() + 7 - self.first_weekday.min(6)) % 7;
        self.month.add_days(-(back as i64))
    }

    fn cell_w(&self) -> f32 {
        (self.rect.2 - 16.0) / 7.0
    }

    /// Every part with its rectangle.
    pub fn parts(&self) -> impl Iterator<Item = (R, Part)> + '_ {
        let r = self.rect;
        let cw = self.cell_w();
        let start = self.grid_start();
        let grid_y = r.1 + HEAD + NAMES_H;
        let arrows = [((r.0 + r.2 - 72.0, r.1 + 6.0, 30.0, 30.0), Part::Prev), ((r.0 + r.2 - 38.0, r.1 + 6.0, 30.0, 30.0), Part::Next)];
        let start = start.to_days();
        let days = (0..42).map(move |i| {
            let d = Date::from_days(start + i);
            ((r.0 + 8.0 + (i % 7) as f32 * cw, grid_y + (i / 7) as f32 * DAY_H, cw, DAY_H), Part::Day(d))
        });
        let foot_y = r.1 + r.3 - FOOT;
        let shortcuts = self.spans.iter().enumerate().map(move |(i, &(dx, bw))| ((r.0 + 8.0 + dx, foot_y + 4.0, bw, 30.0), Part::Shortcut(i as u8)));
        arrows.into_iter().chain(days).chain(shortcuts)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        inside(self.rect, x, y)
    }

    /// Paints the picker. `weekdays` are seven short names in the grid's order
    /// (Monday first unless `first_weekday` moves it); `arrow(cv,
    /// cx, cy, next)` draws the month arrows; `hover(part)` is 0..=1.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, weekdays: &[&str], hover: impl Fn(Part) -> f32, mut arrow: impl FnMut(&mut Canvas, f32, f32, bool)) {
        let th = theme::current();
        let r = self.rect;
        if !cv.visible(r.0 - 12.0, r.1 - 12.0, r.2 + 24.0, r.3 + 24.0) {
            return;
        }
        let radius = th.num("style.control_radius") + 2.0;
        widgets::card(cv, r, radius, th.color("palette.panel"));
        access::add(cv, r, || Info::new(Role::Dialog, &self.title));
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let accent = th.color("palette.accent");
        text.draw(cv, &self.title, r.0 + 14.0, r.1 + 26.0, 14.0, Weight::Medium, fg);
        for (rr, p) in self.parts() {
            match p {
                Part::Prev | Part::Next => {
                    widgets::icon_button(cv, rr.0 + rr.2 / 2.0, rr.1 + rr.3 / 2.0, rr.2, hover(p));
                    arrow(cv, rr.0 + rr.2 / 2.0, rr.1 + rr.3 / 2.0, p == Part::Next);
                }
                Part::Day(d) => {
                    let (cx, cy) = (rr.0 + rr.2 / 2.0, rr.1 + rr.3 / 2.0);
                    let chosen = self.selected == Some(d);
                    access::add(cv, rr, || Info::new(Role::Row, DAYS[d.day as usize - 1]).on(chosen));
                    let _parts = access::quiet(cv);
                    let rad = (rr.3 / 2.0 - 2.0).min(rr.2 / 2.0 - 1.0);
                    if chosen {
                        fill_circle(cv, cx, cy, rad, accent);
                    } else {
                        widgets::highlight(cv, (cx - rad, cy - rad, 2.0 * rad, 2.0 * rad), rad, 0.1, hover(p));
                        if d == self.today {
                            fill_ring(cv, (cx - rad, cy - rad, 2.0 * rad, 2.0 * rad, rad), (cx - rad + 1.5, cy - rad + 1.5, 2.0 * rad - 3.0, 2.0 * rad - 3.0, rad - 1.5), accent);
                        }
                    }
                    let label = DAYS[d.day as usize - 1];
                    let col = if chosen {
                        th.color("palette.on_accent")
                    } else if d.month != self.month.month {
                        th.color("palette.faint")
                    } else {
                        fg
                    };
                    let lw = text.width(label, 12.5, Weight::Regular);
                    text.draw(cv, label, (cx - lw / 2.0).round(), (cy + 4.5).round(), 12.5, Weight::Regular, col);
                }
                Part::Shortcut(i) => {
                    widgets::button(cv, text, rr, &self.shortcuts[i as usize], widgets::ButtonKind::Secondary, hover(p));
                }
            }
        }
        let cw = self.cell_w();
        for (i, name) in weekdays.iter().take(7).enumerate() {
            let lw = text.width(name, 11.0, Weight::Medium);
            let cx = r.0 + 8.0 + i as f32 * cw + cw / 2.0;
            text.draw(cv, name, (cx - lw / 2.0).round(), r.1 + HEAD + 15.0, 11.0, Weight::Medium, muted);
        }
    }
}

const DAYS: [&str; 31] = [
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30",
    "31",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> Date {
        Date::new(y, m, day).unwrap()
    }

    #[test]
    fn date_math() {
        assert_eq!(d(1970, 1, 1).to_days(), 0);
        assert_eq!(Date::from_days(0), d(1970, 1, 1));
        assert_eq!(d(2000, 3, 1).add_days(-1), d(2000, 2, 29));
        assert_eq!(d(1900, 3, 1).add_days(-1), d(1900, 2, 28));
        assert_eq!(d(2026, 12, 31).add_days(1), d(2027, 1, 1));
        assert_eq!(d(1969, 12, 31).to_days(), -1);
        for n in [-800_000, -1, 0, 59, 10_957, 20_807, 2_932_896] {
            assert_eq!(Date::from_days(n).to_days(), n);
        }
        // 20 December 2026 is a Sunday, 1 December a Tuesday.
        assert_eq!(d(2026, 12, 20).weekday(), 6);
        assert_eq!(d(2026, 12, 1).weekday(), 1);
        assert_eq!(d(2026, 1, 31).add_months(1), d(2026, 2, 28));
        assert_eq!(d(2024, 1, 31).add_months(1), d(2024, 2, 29));
        assert_eq!(d(2026, 1, 15).add_months(-13), d(2024, 12, 15));
        assert!(Date::new(2026, 2, 29).is_none());
        assert!(Date::new(2026, 13, 1).is_none());
        assert!(d(2026, 1, 2) > d(2025, 12, 31));
    }

    #[test]
    fn grid_starts_on_monday_and_steps_months() {
        let today = d(2026, 12, 20);
        let mut p = DatePicker::open(&Text::new(), None, today, (0.0, 0.0, 100.0, 30.0), (800.0, 600.0), vec![]);
        assert_eq!(p.month, d(2026, 12, 1));
        // 1 December 2026 is a Tuesday: the grid starts on Monday 30 November.
        assert_eq!(p.grid_start(), d(2026, 11, 30));
        p.step(1);
        assert_eq!(p.month, d(2027, 1, 1));
        p.step(-13);
        assert_eq!(p.month, d(2025, 12, 1));
        let first = p.parts().find(|(_, q)| matches!(q, Part::Day(_))).unwrap().1;
        assert_eq!(first, Part::Day(d(2025, 12, 1)));
        let days: Vec<Date> = p.parts().filter_map(|(_, q)| if let Part::Day(x) = q { Some(x) } else { None }).collect();
        assert_eq!(days.len(), 42);
        assert_eq!(days[41], d(2026, 1, 11));
    }

    #[test]
    fn grid_can_start_on_sunday() {
        let mut p = DatePicker::open(&Text::new(), None, d(2026, 12, 20), (0.0, 0.0, 100.0, 30.0), (800.0, 600.0), vec![]);
        p.first_weekday = 6;
        // 1 December 2026 is a Tuesday: the grid starts on Sunday 29 November.
        assert_eq!(p.grid_start(), d(2026, 11, 29));
        p.step(-2);
        // 1 October 2026 is a Thursday.
        assert_eq!(p.grid_start(), d(2026, 9, 27));
    }

    #[test]
    fn opens_where_there_is_room() {
        let today = d(2026, 12, 20);
        let p = DatePicker::open(&Text::new(), Some(d(2027, 3, 9)), today, (700.0, 500.0, 100.0, 30.0), (800.0, 600.0), vec![]);
        assert_eq!(p.month, d(2027, 3, 1));
        // No room below or right: above the field, pulled inside.
        assert_eq!(p.rect, (800.0 - W - 8.0, 500.0 - H - 4.0, W, H));
    }
}
