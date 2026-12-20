//! Birthdays: the dates a contact's birthday falls on within a range.

use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value};

use crate::model::Contact;

/// (month, day, year?) of a stored birthday ("YYYY-MM-DD" / "--MM-DD").
pub fn parts(b: &str) -> Option<(u32, u32, Option<i32>)> {
    if let Some(md) = b.strip_prefix("--") {
        let (m, d) = md.split_once('-')?;
        return Some((m.parse().ok()?, d.parse().ok()?, None));
    }
    let date = NaiveDate::parse_from_str(b, "%Y-%m-%d").ok()?;
    Some((date.month(), date.day(), Some(date.year())))
}

/// The date the birthday falls on in `year`; 29 February is kept on
/// 28 February in other years.
pub fn in_year(month: u32, day: u32, year: i32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, month, day)
        .or_else(|| (month == 2 && day == 29).then(|| NaiveDate::from_ymd_opt(year, 2, 28)).flatten())
}

/// One occurrence of a contact's birthday.
#[derive(Debug, Clone)]
pub struct Occurrence {
    pub date: NaiveDate,
    pub age: Option<i32>,
}

/// Every occurrence of `birthday` between `from` and `to` (inclusive).
pub fn occurrences(birthday: &str, from: NaiveDate, to: NaiveDate) -> Vec<Occurrence> {
    let Some((m, d, year)) = parts(birthday) else { return Vec::new() };
    let mut out = Vec::new();
    for y in from.year()..=to.year() {
        let Some(date) = in_year(m, d, y) else { continue };
        if date < from || date > to { continue; }
        let age = year.map(|by| y - by).filter(|a| *a >= 0);
        out.push(Occurrence { date, age });
    }
    out
}

/// Birthdays of `contacts` between `from` and `to`, in date order, as JSON.
/// Ranges are capped at two years.
pub fn list(contacts: &[Contact], from: NaiveDate, to: NaiveDate) -> Vec<Value> {
    let to = to.min(from + chrono::Duration::days(731));
    let mut rows: Vec<(NaiveDate, String, Value)> = Vec::new();
    for c in contacts {
        if c.birthday.is_empty() { continue; }
        for o in occurrences(&c.birthday, from, to) {
            rows.push((o.date, c.display_name(), json!({
                "contact_id": c.id,
                "name": c.display_name(),
                "date": o.date.format("%Y-%m-%d").to_string(),
                "birthday": c.birthday,
                "age": o.age,
                "photo_url": c.photo_url(),
            })));
        }
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    rows.into_iter().map(|(_, _, v)| v).collect()
}

/// Parse "YYYY-MM-DD" or "today" / "tomorrow".
pub fn parse_day(s: &str, today: NaiveDate) -> Result<NaiveDate, String> {
    match s.trim().to_lowercase().as_str() {
        "" | "today" => Ok(today),
        "tomorrow" => Ok(today + chrono::Duration::days(1)),
        "yesterday" => Ok(today - chrono::Duration::days(1)),
        other => NaiveDate::parse_from_str(other, "%Y-%m-%d").map_err(|_| format!("invalid date \"{s}\" (use YYYY-MM-DD)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate { NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap() }

    #[test]
    fn occurrences_across_years() {
        let o = occurrences("1990-01-03", d("2026-12-20"), d("2027-01-10"));
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].date, d("2027-01-03"));
        assert_eq!(o[0].age, Some(37));
        let o = occurrences("--12-25", d("2026-12-01"), d("2026-12-31"));
        assert_eq!(o[0].age, None);
    }

    #[test]
    fn leap_day_in_common_years() {
        let o = occurrences("2000-02-29", d("2027-02-01"), d("2027-03-01"));
        assert_eq!(o[0].date, d("2027-02-28"));
        let o = occurrences("2000-02-29", d("2028-02-01"), d("2028-03-01"));
        assert_eq!(o[0].date, d("2028-02-29"));
    }

    #[test]
    fn list_sorts_by_date() {
        let a = Contact { id: "a".into(), given_name: "Zoe".into(), birthday: "--03-01".into(), ..Default::default() };
        let b = Contact { id: "b".into(), given_name: "Al".into(), birthday: "1990-02-01".into(), ..Default::default() };
        let c = Contact { id: "c".into(), given_name: "No".into(), ..Default::default() };
        let rows = list(&[a, b, c], d("2026-01-01"), d("2026-12-31"));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["contact_id"], "b");
        assert_eq!(rows[0]["age"], 36);
    }
}
