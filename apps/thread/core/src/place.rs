//! Where a thing can be put off to. A place may have no hour: "when I get home".

use crate::moment::local;
use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone, Timelike};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    Hour,
    Evening,
    Home,
    Tomorrow,
    Weekend,
}

impl Place {
    pub fn name(self) -> &'static str {
        match self {
            Place::Hour => "hour",
            Place::Evening => "evening",
            Place::Home => "home",
            Place::Tomorrow => "tomorrow",
            Place::Weekend => "weekend",
        }
    }

    pub fn from_name(s: &str) -> Option<Place> {
        [Place::Hour, Place::Evening, Place::Home, Place::Tomorrow, Place::Weekend].into_iter().find(|p| p.name() == s)
    }

    /// When a thing put here comes back; `None` for a place without an hour.
    pub fn due(self, now: i64) -> Option<i64> {
        let day = crate::moment::day_of(now);
        match self {
            Place::Hour => Some(now + 3600),
            Place::Evening => Some(local(day, "19:00")),
            Place::Home => None,
            Place::Tomorrow => Some(local(day + Duration::days(1), "08:00")),
            Place::Weekend => Some(local(saturday(day), "09:00")),
        }
    }
}

/// The next Saturday after `day`.
fn saturday(day: NaiveDate) -> NaiveDate {
    let n = (5 + 7 - i64::from(day.weekday().num_days_from_monday())) % 7;
    day + Duration::days(if n == 0 { 7 } else { n })
}

/// The places worth offering now, in the order they come. `away`: home is known and
/// this is not it.
pub fn offered(now: i64, away: bool) -> Vec<Place> {
    let t = Local.timestamp_opt(now, 0).single();
    let hour = t.map_or(12, |t| t.hour());
    let weekday = t.map_or(0, |t| t.weekday().num_days_from_monday());
    let mut v = vec![Place::Hour];
    if (5..17).contains(&hour) {
        v.push(Place::Evening);
    }
    if away {
        v.push(Place::Home);
    }
    v.push(Place::Tomorrow);
    // On Friday the weekend is tomorrow.
    if weekday < 4 {
        v.push(Place::Weekend);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moment::day_of;

    #[test]
    fn places_come_in_order_and_later_than_now() {
        // A Tuesday.
        let d = NaiveDate::from_ymd_opt(2026, 12, 29).unwrap();
        for h in 0..24 {
            let now = local(d, &format!("{h:02}:30"));
            let due: Vec<i64> = offered(now, false).into_iter().filter_map(|p| p.due(now)).collect();
            assert!(due.iter().all(|t| *t > now), "{h}");
            assert!(due.windows(2).all(|w| w[0] <= w[1]), "{h}: {due:?}");
        }
        let now = local(d, "15:40");
        assert_eq!(offered(now, true), [Place::Hour, Place::Evening, Place::Home, Place::Tomorrow, Place::Weekend]);
        assert_eq!(day_of(Place::Weekend.due(now).unwrap()), NaiveDate::from_ymd_opt(2027, 1, 2).unwrap());
        assert_eq!(Place::from_name("home"), Some(Place::Home));
    }
}
