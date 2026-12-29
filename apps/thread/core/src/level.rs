//! Farther from today: days of a month, months of a year.

use crate::group::{gather, LINES};
use crate::moment::{bounds, day_of, month, ym};
use crate::{Moment, Open, When};
use chrono::NaiveDate;
use std::collections::BTreeMap;

/// How far the thread is seen from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Today with what comes; `None`, or one day of the past.
    Day(Option<NaiveDate>),
    Month(i32, u32),
    Year(i32),
}

impl Level {
    /// The level that holds this one, `None` from a year.
    pub fn up(self, today: NaiveDate) -> Option<Level> {
        match self {
            Level::Day(d) => {
                let (y, m) = ym(d.unwrap_or(today));
                Some(Level::Month(y, m))
            }
            Level::Month(y, _) => Some(Level::Year(y)),
            Level::Year(_) => None,
        }
    }

    /// First second in, first second out.
    pub fn span(self, today: NaiveDate) -> (i64, i64) {
        match self {
            Level::Day(d) => bounds(d.unwrap_or(today)),
            Level::Month(y, m) => {
                let (a, b) = month(y, m);
                (bounds(a).0, bounds(b).0)
            }
            Level::Year(y) => (bounds(month(y, 1).0).0, bounds(month(y + 1, 1).0).0),
        }
    }
}

/// A month as its days, a year as its months: each a point that holds its own things.
/// Their ids are "day:2026-12-24" and "month:2026-12".
pub fn far(things: Vec<Moment>, level: Level, now: i64) -> Vec<Moment> {
    let mut by: BTreeMap<(i32, u32, u32), Vec<Moment>> = BTreeMap::new();
    for m in things {
        let d = day_of(m.at);
        let (y, mo) = ym(d);
        let key = if matches!(level, Level::Year(_)) { (y, mo, 0) } else { (y, mo, chrono::Datelike::day(&d)) };
        by.entry(key).or_default().push(m);
    }
    by.into_iter()
        .map(|((y, mo, d), mut inside)| {
            if d != 0 && inside.len() == 1 {
                // A day with one thing is that thing.
                return inside.remove(0);
            }
            let day = NaiveDate::from_ymd_opt(y, mo, d.max(1)).unwrap_or_default();
            let (id, span) = if d == 0 { (format!("month:{y}-{mo:02}"), Level::Month(y, mo).span(day)) } else { (format!("day:{}", day.format("%Y-%m-%d")), bounds(day)) };
            let when = if span.1 <= now { When::Past } else if span.0 > now { When::Next } else { When::Now };
            let app = heaviest(&inside);
            let picture = inside.iter().rev().find_map(|m| m.picture.clone());
            Moment { id, app, title: names(&inside).join("\n"), at: span.0, end: span.1, all_day: true, when, open: Open::Inside, picture, inside, ..Default::default() }
        })
        .collect()
}

/// The app with the most things.
fn heaviest(v: &[Moment]) -> String {
    let mut n: BTreeMap<&str, usize> = BTreeMap::new();
    for m in v {
        *n.entry(&m.app).or_default() += 1;
    }
    n.into_iter().max_by_key(|x| x.1).map(|x| x.0.to_string()).unwrap_or_default()
}

/// The one or two names a day or a month goes by: appointments first, then its
/// largest groups, then what stands alone.
pub fn names(things: &[Moment]) -> Vec<String> {
    let points = gather(things.to_vec(), LINES);
    let mut best: Vec<(usize, &str)> = Vec::new();
    for m in &points {
        let title = m.title.as_str();
        if title.is_empty() || best.iter().any(|b| b.1 == title) {
            continue;
        }
        let weight = match (m.app.as_str(), m.is_group()) {
            ("calendar", _) => 1000,
            (_, true) => 10 + m.count(),
            ("notes", _) => 9,
            ("tasks", _) => 5,
            ("mail", _) => 1,
            _ => 3,
        };
        best.push((weight, title));
    }
    best.sort_by_key(|b| std::cmp::Reverse(b.0));
    best.into_iter().take(2).map(|b| b.1.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moment::local;

    fn d(m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, m, d).unwrap()
    }

    fn m(app: &str, title: &str, day: NaiveDate, h: &str) -> Moment {
        Moment { id: format!("{app}:{title}:{day}{h}"), app: app.into(), title: title.into(), place: title.into(), at: local(day, h), ..Default::default() }
    }

    #[test]
    fn a_month_is_its_days_and_a_year_its_months() {
        let mut v = vec![m("calendar", "Eve", d(12, 24), "20:00"), m("notes", "Menu", d(12, 24), "10:00"), m("mail", "Bill", d(11, 3), "09:00")];
        v.extend((0..30).map(|i| m("photos", "Site", d(12, 20), &format!("10:{i:02}"))));
        let now = local(d(12, 29), "12:00");
        let days = far(v.clone().into_iter().filter(|x| ym(day_of(x.at)).1 == 12).collect(), Level::Month(2026, 12), now);
        assert_eq!(days.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["day:2026-12-20", "day:2026-12-24"]);
        assert_eq!(days[0].title, "Site");
        assert_eq!(days[0].count(), 30);
        assert_eq!(days[1].title, "Eve\nMenu");
        let months = far(v, Level::Year(2026), now);
        assert_eq!(months.iter().map(|x| (x.id.as_str(), x.when)).collect::<Vec<_>>(), [("month:2026-11", When::Past), ("month:2026-12", When::Now)]);
    }

    #[test]
    fn a_day_with_one_thing_is_that_thing() {
        let days = far(vec![m("notes", "Menu", d(12, 24), "10:00")], Level::Month(2026, 12), local(d(12, 29), "12:00"));
        assert_eq!((days.len(), days[0].title.as_str(), days[0].is_group()), (1, "Menu", false));
    }

    #[test]
    fn levels_go_up_to_the_year() {
        let t = d(12, 29);
        assert_eq!(Level::Day(None).up(t), Some(Level::Month(2026, 12)));
        assert_eq!(Level::Month(2026, 12).up(t), Some(Level::Year(2026)));
        assert_eq!(Level::Year(2026).up(t), None);
        assert_eq!(Level::Day(None).span(t), bounds(t));
    }
}
