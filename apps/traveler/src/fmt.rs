//! Distances, times and dates as the interface's language writes them.

use chrono::{DateTime, Local, TimeZone};
use lite_ui::i18n;

pub fn coords(lat: f64, lon: f64) -> String {
    format!("{lat:.5}, {lon:.5}")
}

/// Miles only where the interface speaks English and the region drives in
/// them.
pub fn region_uses_miles() -> bool {
    if i18n::language() != "en" {
        return false;
    }
    let loc = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).unwrap_or_default();
    ["_US", "_GB", "_LR", "_MM"].iter().any(|r| loc.contains(r))
}

struct Units {
    km: &'static str,
    m: &'static str,
    mi: &'static str,
    ft: &'static str,
    h: &'static str,
    min: &'static str,
}

fn units() -> Units {
    match i18n::language() {
        "ru" => Units { km: "км", m: "м", mi: "миль", ft: "фут", h: "ч", min: "мин" },
        "uk" => Units { km: "км", m: "м", mi: "миль", ft: "фут", h: "год", min: "хв" },
        "bg" => Units { km: "км", m: "м", mi: "мили", ft: "фута", h: "ч", min: "мин" },
        "el" => Units { km: "χλμ.", m: "μ.", mi: "μίλια", ft: "πόδια", h: "ώ.", min: "λ." },
        "pl" => Units { h: "godz.", ..LATIN },
        "fi" => Units { h: "t", ..LATIN },
        "da" => Units { h: "t.", min: "min.", ..LATIN },
        "de" => Units { h: "Std.", min: "Min.", ..LATIN },
        "nl" => Units { h: "u", ..LATIN },
        _ => LATIN,
    }
}

const LATIN: Units = Units { km: "km", m: "m", mi: "mi", ft: "ft", h: "h", min: "min" };

/// A number with the language's decimal mark.
pub fn number(v: f64, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    let point = matches!(i18n::language(), "en" | "ga" | "mt");
    if point { s } else { s.replace('.', ",") }
}

pub fn distance(m: f64, miles: bool) -> String {
    let u = units();
    if miles {
        let ft = m * 3.28084;
        if ft < 1000.0 {
            let near = (ft / 50.0).round() * 50.0;
            return format!("{} {}", number(if near > 0.0 { near } else { ft.round() }, 0), u.ft);
        }
        let mi = m / 1609.344;
        return format!("{} {}", number(mi, usize::from(mi < 10.0)), u.mi);
    }
    if m < 1000.0 {
        let step = if m < 100.0 { 5.0 } else { 10.0 };
        let near = (m / step).round() * step;
        if near < 1000.0 {
            return format!("{} {}", number(near, 0), u.m);
        }
    }
    let km = m / 1000.0;
    format!("{} {}", number(km, usize::from(km < 10.0)), u.km)
}

pub fn speed(ms: f64, miles: bool) -> String {
    if miles {
        format!("{} mph", number(ms * 2.236_94, 0))
    } else {
        let u = units();
        format!("{} {}/{}", number(ms * 3.6, 0), u.km.trim_end_matches('.'), u.h.trim_end_matches('.'))
    }
}

pub fn duration(seconds: f64) -> String {
    let u = units();
    let min = (seconds / 60.0).round().max(1.0) as u64;
    match (min / 60, min % 60) {
        (0, m) => format!("{m} {}", u.min),
        (h, 0) => format!("{h} {}", u.h),
        (h, m) => format!("{h} {} {m} {}", u.h, u.min),
    }
}

pub fn clock(t: DateTime<Local>) -> String {
    t.format("%H:%M").to_string()
}

/// A day, "21 dic 2026" (`lite.traveler.months`: short names, comma apart).
pub fn day(d: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    let months = i18n::t("lite.traveler.months");
    let month = months.split(',').nth(d.month0() as usize).unwrap_or("").trim();
    format!("{} {month} {}", d.day(), d.year())
}

/// The local day of a stored UTC time.
pub fn stored_day(ts: Option<&str>) -> String {
    ts.and_then(lite_traveler_core::store::parse_ts).map(|t| day(Local.from_utc_datetime(&t).date_naive())).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_and_times() {
        assert_eq!(distance(43.0, false), "45 m");
        assert_eq!(distance(996.0, false), "1.0 km");
        assert_eq!(distance(12_345.0, false), "12 km");
        assert_eq!(distance(30.0, true), "100 ft");
        assert_eq!(distance(5000.0, true), "3.1 mi");
        assert_eq!(duration(20.0), "1 min");
        assert_eq!(duration(3600.0), "1 h");
        assert_eq!(duration(5400.0), "1 h 30 min");
        assert_eq!(speed(10.0, false), "36 km/h");
    }
}
