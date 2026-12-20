//! A date-level RFC 5545 recurrence engine.
//!
//! Events keep their wall-clock times; recurrence only decides on which
//! *dates* an occurrence starts, so the engine works on `NaiveDate`s.
//!
//! Supported: `FREQ` = DAILY / WEEKLY / MONTHLY / YEARLY, `INTERVAL`,
//! `COUNT`, `UNTIL` (date or date-time, compared by date), `BYDAY` (with
//! ordinals such as `2TU` / `-1FR` in monthly and yearly rules), `BYMONTHDAY`
//! (negative counts from the month's end), `BYMONTH`, `BYSETPOS` and `WKST`.
//! Other parts (`BYYEARDAY`, `BYWEEKNO`, `BYHOUR`...) are kept in the stored
//! string, so an exported or synced rule round-trips, but they are ignored
//! when expanding (documented in docs/README.md).

use chrono::{Datelike, Days, Duration, NaiveDate, Weekday};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Freq {
    pub fn as_str(self) -> &'static str {
        match self {
            Freq::Daily => "DAILY",
            Freq::Weekly => "WEEKLY",
            Freq::Monthly => "MONTHLY",
            Freq::Yearly => "YEARLY",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "DAILY" | "DAY" | "DAYS" => Some(Freq::Daily),
            "WEEKLY" | "WEEK" | "WEEKS" => Some(Freq::Weekly),
            "MONTHLY" | "MONTH" | "MONTHS" => Some(Freq::Monthly),
            "YEARLY" | "YEAR" | "YEARS" | "ANNUALLY" => Some(Freq::Yearly),
            _ => None,
        }
    }
}

/// One `BYDAY` entry: an optional ordinal (`2` in `2TU`, `-1` in `-1FR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByDay {
    pub nth: i32,
    pub weekday: Weekday,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub freq: Freq,
    pub interval: u32,
    pub count: Option<u32>,
    pub until: Option<NaiveDate>,
    pub by_day: Vec<ByDay>,
    pub by_month_day: Vec<i32>,
    pub by_month: Vec<u32>,
    pub by_set_pos: Vec<i32>,
    pub wkst: Weekday,
    /// Parts this engine does not interpret, kept verbatim ("BYYEARDAY=1").
    pub extra: Vec<String>,
}

pub fn weekday_code(w: Weekday) -> &'static str {
    match w {
        Weekday::Mon => "MO",
        Weekday::Tue => "TU",
        Weekday::Wed => "WE",
        Weekday::Thu => "TH",
        Weekday::Fri => "FR",
        Weekday::Sat => "SA",
        Weekday::Sun => "SU",
    }
}

pub fn parse_weekday(s: &str) -> Option<Weekday> {
    let t = s.trim().to_ascii_uppercase();
    let code = if t.len() >= 2 { &t[..2] } else { t.as_str() };
    Some(match code {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

fn parse_by_day(s: &str) -> Option<ByDay> {
    let t = s.trim();
    if t.len() < 2 {
        return None;
    }
    let (num, day) = t.split_at(t.len() - 2);
    let weekday = parse_weekday(day)?;
    let nth = if num.is_empty() || num == "+" {
        0
    } else {
        num.trim_start_matches('+').parse::<i32>().ok()?
    };
    if nth.abs() > 53 {
        return None;
    }
    Some(ByDay { nth, weekday })
}

/// A date from an RRULE `UNTIL` ("20270101", "20270101T235959Z") or ISO.
pub fn parse_until(s: &str) -> Option<NaiveDate> {
    let t = s.trim();
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
    let digits = digits.replace('-', "");
    if digits.len() < 8 {
        return None;
    }
    let date = NaiveDate::parse_from_str(&digits[..8], "%Y%m%d").ok()?;
    // A UTC date-time names a moment; in a zone east of UTC that moment can
    // fall on the next local day. Convert when a time is present.
    if let Some(rest) = t.split('T').nth(1) {
        if rest.ends_with('Z') && rest.len() >= 7 {
            let hms: String = rest.chars().filter(|c| c.is_ascii_digit()).collect();
            if hms.len() >= 6 {
                if let Some(ndt) = date.and_hms_opt(
                    hms[0..2].parse().ok()?,
                    hms[2..4].parse().ok()?,
                    hms[4..6].parse().ok()?,
                ) {
                    let utc = chrono::TimeZone::from_utc_datetime(&chrono::Utc, &ndt);
                    return Some(utc.with_timezone(&chrono::Local).date_naive());
                }
            }
        }
    }
    Some(date)
}

impl Rule {
    pub fn new(freq: Freq) -> Self {
        Rule {
            freq,
            interval: 1,
            count: None,
            until: None,
            by_day: Vec::new(),
            by_month_day: Vec::new(),
            by_month: Vec::new(),
            by_set_pos: Vec::new(),
            wkst: Weekday::Mon,
            extra: Vec::new(),
        }
    }

    /// Parse an RRULE value (with or without the `RRULE:` prefix).
    pub fn parse(s: &str) -> Result<Rule, String> {
        let body = s.trim();
        let body = body
            .strip_prefix("RRULE:")
            .or_else(|| body.strip_prefix("rrule:"))
            .unwrap_or(body);
        let mut freq = None;
        let mut rule = Rule::new(Freq::Daily);
        for part in body.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let (k, v) = part
                .split_once('=')
                .ok_or_else(|| format!("invalid recurrence part \"{part}\""))?;
            let key = k.trim().to_ascii_uppercase();
            let v = v.trim();
            match key.as_str() {
                "FREQ" => {
                    freq = Some(Freq::parse(v).ok_or_else(|| {
                        format!("unsupported recurrence frequency \"{v}\" (use DAILY, WEEKLY, MONTHLY or YEARLY)")
                    })?)
                }
                "INTERVAL" => {
                    let n: u32 = v.parse().map_err(|_| format!("invalid INTERVAL \"{v}\""))?;
                    rule.interval = n.clamp(1, 1000);
                }
                "COUNT" => {
                    let n: u32 = v.parse().map_err(|_| format!("invalid COUNT \"{v}\""))?;
                    rule.count = Some(n.clamp(1, 10_000));
                }
                "UNTIL" => {
                    rule.until = Some(parse_until(v).ok_or_else(|| format!("invalid UNTIL \"{v}\""))?);
                }
                "BYDAY" => {
                    for d in v.split(',').filter(|d| !d.trim().is_empty()) {
                        rule.by_day.push(parse_by_day(d).ok_or_else(|| format!("invalid BYDAY \"{d}\""))?);
                    }
                }
                "BYMONTHDAY" => {
                    for d in v.split(',').filter(|d| !d.trim().is_empty()) {
                        let n: i32 = d.trim().parse().map_err(|_| format!("invalid BYMONTHDAY \"{d}\""))?;
                        if n == 0 || n.abs() > 31 {
                            return Err(format!("invalid BYMONTHDAY \"{d}\""));
                        }
                        rule.by_month_day.push(n);
                    }
                }
                "BYMONTH" => {
                    for d in v.split(',').filter(|d| !d.trim().is_empty()) {
                        let n: u32 = d.trim().parse().map_err(|_| format!("invalid BYMONTH \"{d}\""))?;
                        if !(1..=12).contains(&n) {
                            return Err(format!("invalid BYMONTH \"{d}\""));
                        }
                        rule.by_month.push(n);
                    }
                }
                "BYSETPOS" => {
                    for d in v.split(',').filter(|d| !d.trim().is_empty()) {
                        let n: i32 = d.trim().parse().map_err(|_| format!("invalid BYSETPOS \"{d}\""))?;
                        if n == 0 || n.abs() > 366 {
                            return Err(format!("invalid BYSETPOS \"{d}\""));
                        }
                        rule.by_set_pos.push(n);
                    }
                }
                "WKST" => {
                    rule.wkst = parse_weekday(v).ok_or_else(|| format!("invalid WKST \"{v}\""))?;
                }
                _ => rule.extra.push(format!("{key}={v}")),
            }
        }
        rule.freq = freq.ok_or("recurrence rule needs FREQ")?;
        if rule.count.is_some() && rule.until.is_some() {
            // RFC 5545 forbids both; keep the stricter end.
            rule.count = None;
        }
        Ok(rule)
    }

    /// Serialize back to an RRULE value (no `RRULE:` prefix).
    pub fn to_rrule(&self) -> String {
        let mut parts = vec![format!("FREQ={}", self.freq.as_str())];
        if self.interval > 1 {
            parts.push(format!("INTERVAL={}", self.interval));
        }
        if let Some(c) = self.count {
            parts.push(format!("COUNT={c}"));
        }
        if let Some(u) = self.until {
            parts.push(format!("UNTIL={}", u.format("%Y%m%d")));
        }
        if !self.by_day.is_empty() {
            let days: Vec<String> = self
                .by_day
                .iter()
                .map(|d| {
                    if d.nth == 0 {
                        weekday_code(d.weekday).to_string()
                    } else {
                        format!("{}{}", d.nth, weekday_code(d.weekday))
                    }
                })
                .collect();
            parts.push(format!("BYDAY={}", days.join(",")));
        }
        if !self.by_month_day.is_empty() {
            let v: Vec<String> = self.by_month_day.iter().map(|d| d.to_string()).collect();
            parts.push(format!("BYMONTHDAY={}", v.join(",")));
        }
        if !self.by_month.is_empty() {
            let v: Vec<String> = self.by_month.iter().map(|d| d.to_string()).collect();
            parts.push(format!("BYMONTH={}", v.join(",")));
        }
        if !self.by_set_pos.is_empty() {
            let v: Vec<String> = self.by_set_pos.iter().map(|d| d.to_string()).collect();
            parts.push(format!("BYSETPOS={}", v.join(",")));
        }
        if self.wkst != Weekday::Mon {
            parts.push(format!("WKST={}", weekday_code(self.wkst)));
        }
        parts.extend(self.extra.iter().cloned());
        parts.join(";")
    }

    /// A JSON view for the window and the tools.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "freq": self.freq.as_str().to_ascii_lowercase(),
            "interval": self.interval,
            "count": self.count,
            "until": self.until.map(|u| u.format("%Y-%m-%d").to_string()),
            "byday": self.by_day.iter().map(|d| if d.nth == 0 {
                weekday_code(d.weekday).to_string()
            } else {
                format!("{}{}", d.nth, weekday_code(d.weekday))
            }).collect::<Vec<_>>(),
            "bymonthday": self.by_month_day,
            "bymonth": self.by_month,
            "bysetpos": self.by_set_pos,
        })
    }

    /// Build a rule from the friendly JSON shape the window and the tools
    /// send: `{ freq, interval?, byday?, bymonthday?, bymonth?, bysetpos?,
    /// until?, count? }`. `byday` / `bymonthday` may be arrays or
    /// comma-separated strings.
    pub fn from_json(v: &serde_json::Value) -> Result<Rule, String> {
        if let Some(s) = v.as_str() {
            let s = s.trim();
            if s.contains('=') {
                return Rule::parse(s);
            }
            let freq = Freq::parse(s).ok_or_else(|| format!("unsupported recurrence \"{s}\""))?;
            return Ok(Rule::new(freq));
        }
        let obj = v.as_object().ok_or("recurrence must be an object or an RRULE string")?;
        let freq_s = obj
            .get("freq")
            .or_else(|| obj.get("frequency"))
            .and_then(|f| f.as_str())
            .ok_or("recurrence needs freq (daily, weekly, monthly, yearly)")?;
        let freq = Freq::parse(freq_s).ok_or_else(|| format!("unsupported recurrence frequency \"{freq_s}\""))?;
        let mut rule = Rule::new(freq);
        if let Some(n) = obj.get("interval").and_then(json_u64) {
            rule.interval = (n as u32).clamp(1, 1000);
        }
        if let Some(n) = obj.get("count").and_then(json_u64) {
            if n > 0 {
                rule.count = Some((n as u32).clamp(1, 10_000));
            }
        }
        if let Some(u) = obj.get("until").and_then(|u| u.as_str()).filter(|u| !u.trim().is_empty()) {
            let date = crate::date::normalize_date(u).ok().and_then(|d| crate::date::parse_date(&d));
            rule.until = Some(date.or_else(|| parse_until(u)).ok_or_else(|| format!("invalid until \"{u}\""))?);
            rule.count = None;
        }
        for item in json_list(obj.get("byday").or_else(|| obj.get("weekdays"))) {
            rule.by_day.push(parse_by_day(&item).ok_or_else(|| format!("invalid weekday \"{item}\""))?);
        }
        for item in json_list(obj.get("bymonthday").or_else(|| obj.get("monthday"))) {
            let n: i32 = item.parse().map_err(|_| format!("invalid month day \"{item}\""))?;
            if n == 0 || n.abs() > 31 {
                return Err(format!("invalid month day \"{item}\""));
            }
            rule.by_month_day.push(n);
        }
        for item in json_list(obj.get("bymonth")) {
            let n: u32 = item.parse().map_err(|_| format!("invalid month \"{item}\""))?;
            if !(1..=12).contains(&n) {
                return Err(format!("invalid month \"{item}\""));
            }
            rule.by_month.push(n);
        }
        for item in json_list(obj.get("bysetpos")) {
            let n: i32 = item.parse().map_err(|_| format!("invalid set position \"{item}\""))?;
            if n == 0 || n.abs() > 366 {
                return Err(format!("invalid set position \"{item}\""));
            }
            rule.by_set_pos.push(n);
        }
        Ok(rule)
    }

    /// Fill in the parts a rule implies from its first date, so the stored
    /// rule says plainly what it does (a weekly rule names its weekday).
    pub fn anchored(mut self, start: NaiveDate) -> Rule {
        if self.freq == Freq::Weekly && self.by_day.is_empty() {
            self.by_day.push(ByDay { nth: 0, weekday: start.weekday() });
        }
        self
    }

    /// Expand the occurrence start dates that fall in `[from, to]`, in order.
    /// `start` is the series' first date (DTSTART), always an occurrence.
    /// `excluded` dates still count towards `COUNT` (RFC 5545) but are not
    /// returned. At most `limit` dates are returned.
    pub fn expand(
        &self,
        start: NaiveDate,
        from: NaiveDate,
        to: NaiveDate,
        excluded: &[NaiveDate],
        limit: usize,
    ) -> Vec<NaiveDate> {
        let mut out = Vec::new();
        if to < start || limit == 0 {
            return out;
        }
        let mut emitted: u32 = 0;
        let mut emit = |d: NaiveDate, out: &mut Vec<NaiveDate>| -> bool {
            // Returns false when the series is over.
            if let Some(c) = self.count {
                if emitted >= c {
                    return false;
                }
            }
            if let Some(u) = self.until {
                if d > u {
                    return false;
                }
            }
            if d > to {
                return false;
            }
            emitted += 1;
            if d >= from && !excluded.contains(&d) {
                out.push(d);
            }
            out.len() < limit
        };

        // DTSTART is the first occurrence whether or not it matches the rule.
        if !emit(start, &mut out) {
            return out;
        }
        // Periods with no match (BYMONTHDAY=31 in February-only rules) must
        // not spin forever: cap the number of empty periods in a row.
        let mut empty_run = 0u32;
        let interval = self.interval.max(1) as i64;
        let mut period: i64 = 0;
        loop {
            let candidates = self.period_dates(start, period * interval);
            period += 1;
            let Some(candidates) = candidates else { return out };
            let mut any = false;
            for d in candidates {
                if d <= start {
                    continue;
                }
                any = true;
                if !emit(d, &mut out) {
                    return out;
                }
            }
            if any {
                empty_run = 0;
            } else {
                empty_run += 1;
                if empty_run > 2000 {
                    return out;
                }
            }
            if period > 200_000 {
                return out;
            }
        }
    }

    /// The candidate dates of the period `offset` units (days, weeks, months,
    /// years) after the one holding `start`, sorted; `None` past year 9999.
    fn period_dates(&self, start: NaiveDate, offset: i64) -> Option<Vec<NaiveDate>> {
        let mut dates: Vec<NaiveDate> = match self.freq {
            Freq::Daily => {
                let d = start.checked_add_signed(Duration::days(offset))?;
                if self.matches_filters(d, true) { vec![d] } else { vec![] }
            }
            Freq::Weekly => {
                let back = (7 + start.weekday().num_days_from_monday() as i64
                    - self.wkst.num_days_from_monday() as i64)
                    % 7;
                let week_start = start
                    .checked_sub_signed(Duration::days(back))?
                    .checked_add_signed(Duration::weeks(offset))?;
                let wanted: Vec<Weekday> = if self.by_day.is_empty() {
                    vec![start.weekday()]
                } else {
                    self.by_day.iter().map(|d| d.weekday).collect()
                };
                (0..7)
                    .filter_map(|i| week_start.checked_add_days(Days::new(i)))
                    .filter(|d| wanted.contains(&d.weekday()))
                    .filter(|d| self.by_month.is_empty() || self.by_month.contains(&d.month()))
                    .collect()
            }
            Freq::Monthly => {
                let months = start.year() as i64 * 12 + start.month0() as i64 + offset;
                let (y, m) = ((months / 12) as i32, (months % 12) as u32 + 1);
                if y > 9999 {
                    return None;
                }
                if !self.by_month.is_empty() && !self.by_month.contains(&m) {
                    vec![]
                } else {
                    self.month_dates(y, m, start)
                }
            }
            Freq::Yearly => {
                let y = start.year() as i64 + offset;
                if y > 9999 {
                    return None;
                }
                let y = y as i32;
                let months: Vec<u32> = if !self.by_month.is_empty() {
                    self.by_month.clone()
                } else if !self.by_day.is_empty() && self.by_month_day.is_empty() {
                    // BYDAY alone in a yearly rule: ordinals count in the year.
                    return Some(self.apply_set_pos(self.year_weekdays(y)));
                } else {
                    vec![start.month()]
                };
                let mut v = Vec::new();
                for m in months {
                    v.extend(self.month_dates(y, m, start));
                }
                v
            }
        };
        dates.sort();
        dates.dedup();
        Some(if matches!(self.freq, Freq::Monthly | Freq::Yearly | Freq::Weekly) {
            self.apply_set_pos(dates)
        } else {
            dates
        })
    }

    /// Daily rules use BY* parts as filters.
    fn matches_filters(&self, d: NaiveDate, with_day: bool) -> bool {
        if !self.by_month.is_empty() && !self.by_month.contains(&d.month()) {
            return false;
        }
        if !self.by_month_day.is_empty() {
            let dim = days_in_month(d.year(), d.month()) as i32;
            let day = d.day() as i32;
            if !self.by_month_day.iter().any(|&n| n == day || (n < 0 && dim + n + 1 == day)) {
                return false;
            }
        }
        if with_day && !self.by_day.is_empty() && !self.by_day.iter().any(|b| b.weekday == d.weekday()) {
            return false;
        }
        true
    }

    /// Candidate days of one month for monthly/yearly rules.
    fn month_dates(&self, y: i32, m: u32, start: NaiveDate) -> Vec<NaiveDate> {
        let dim = days_in_month(y, m);
        let by_md: Vec<NaiveDate> = self
            .by_month_day
            .iter()
            .filter_map(|&n| {
                let day = if n > 0 { n } else { dim as i32 + n + 1 };
                if day < 1 || day > dim as i32 {
                    None
                } else {
                    NaiveDate::from_ymd_opt(y, m, day as u32)
                }
            })
            .collect();
        if !self.by_day.is_empty() {
            let days = self.month_weekdays(y, m);
            if self.by_month_day.is_empty() {
                days
            } else {
                days.into_iter().filter(|d| by_md.contains(d)).collect()
            }
        } else if !self.by_month_day.is_empty() {
            by_md
        } else {
            // The start's day of month; a month without it has no occurrence.
            NaiveDate::from_ymd_opt(y, m, start.day()).into_iter().collect()
        }
    }

    /// BYDAY within a month: every matching weekday, or the nth one.
    fn month_weekdays(&self, y: i32, m: u32) -> Vec<NaiveDate> {
        let dim = days_in_month(y, m);
        let all: Vec<NaiveDate> = (1..=dim).filter_map(|d| NaiveDate::from_ymd_opt(y, m, d)).collect();
        self.pick_weekdays(&all)
    }

    fn year_weekdays(&self, y: i32) -> Vec<NaiveDate> {
        let mut all = Vec::with_capacity(366);
        let mut d = match NaiveDate::from_ymd_opt(y, 1, 1) {
            Some(d) => d,
            None => return all,
        };
        while d.year() == y {
            all.push(d);
            d = match d.succ_opt() {
                Some(n) => n,
                None => break,
            };
        }
        self.pick_weekdays(&all)
    }

    fn pick_weekdays(&self, all: &[NaiveDate]) -> Vec<NaiveDate> {
        let mut out = Vec::new();
        for b in &self.by_day {
            let matching: Vec<NaiveDate> = all.iter().copied().filter(|d| d.weekday() == b.weekday).collect();
            if b.nth == 0 {
                out.extend(matching);
            } else if b.nth > 0 {
                if let Some(d) = matching.get(b.nth as usize - 1) {
                    out.push(*d);
                }
            } else {
                let idx = matching.len() as i32 + b.nth;
                if idx >= 0 {
                    out.push(matching[idx as usize]);
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    fn apply_set_pos(&self, dates: Vec<NaiveDate>) -> Vec<NaiveDate> {
        if self.by_set_pos.is_empty() || dates.is_empty() {
            return dates;
        }
        let n = dates.len() as i32;
        let mut out: Vec<NaiveDate> = self
            .by_set_pos
            .iter()
            .filter_map(|&p| {
                let idx = if p > 0 { p - 1 } else { n + p };
                (0..n).contains(&idx).then(|| dates[idx as usize])
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Whether the series has a last occurrence (COUNT or UNTIL).
    pub fn is_finite(&self) -> bool {
        self.count.is_some() || self.until.is_some()
    }

    /// The last occurrence date of a finite series (None when endless).
    pub fn last_date(&self, start: NaiveDate) -> Option<NaiveDate> {
        if let Some(u) = self.until {
            return self.expand(start, start, u, &[], usize::MAX).last().copied().or(Some(start));
        }
        if let Some(c) = self.count {
            let far = NaiveDate::from_ymd_opt(9999, 12, 31)?;
            let v = self.expand(start, start, far, &[], c as usize);
            return v.last().copied();
        }
        None
    }

    /// How many occurrences (excluded ones included) start before `date`.
    pub fn count_before(&self, start: NaiveDate, date: NaiveDate) -> u32 {
        match date.pred_opt() {
            Some(prev) if prev >= start => self.expand(start, start, prev, &[], usize::MAX).len() as u32,
            _ => 0,
        }
    }
}

fn json_u64(v: &serde_json::Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn json_list(v: Option<&serde_json::Value>) -> Vec<String> {
    match v {
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .filter_map(|x| match x {
                serde_json::Value::String(s) => Some(s.trim().to_string()),
                serde_json::Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect(),
        Some(serde_json::Value::String(s)) => s
            .split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        Some(serde_json::Value::Number(n)) => vec![n.to_string()],
        _ => Vec::new(),
    }
}

pub fn days_in_month(y: i32, m: u32) -> u32 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    NaiveDate::from_ymd_opt(ny, nm, 1)
        .and_then(|d| d.pred_opt())
        .map(|d| d.day())
        .unwrap_or(30)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }
    fn ds(v: &[NaiveDate]) -> Vec<String> {
        v.iter().map(|x| x.format("%Y-%m-%d").to_string()).collect()
    }
    fn far() -> NaiveDate {
        d("2100-01-01")
    }

    #[test]
    fn daily_with_interval_and_count() {
        let r = Rule::parse("FREQ=DAILY;INTERVAL=2;COUNT=4").unwrap();
        let v = r.expand(d("2026-12-30"), d("2026-01-01"), far(), &[], 100);
        assert_eq!(ds(&v), ["2026-12-30", "2027-01-01", "2027-01-03", "2027-01-05"]);
    }

    #[test]
    fn weekly_by_day_until() {
        let r = Rule::parse("FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20261216").unwrap();
        let v = r.expand(d("2026-12-07"), d("2026-12-01"), far(), &[], 100);
        assert_eq!(ds(&v), ["2026-12-07", "2026-12-09", "2026-12-14", "2026-12-16"]);
    }

    #[test]
    fn biweekly_keeps_its_rhythm_inside_a_range() {
        let r = Rule::parse("FREQ=WEEKLY;INTERVAL=2;BYDAY=FR").unwrap();
        let v = r.expand(d("2026-12-04"), d("2027-01-01"), d("2027-01-31"), &[], 100);
        assert_eq!(ds(&v), ["2027-01-01", "2027-01-15", "2027-01-29"]);
    }

    #[test]
    fn monthly_by_month_day_skips_short_months() {
        let r = Rule::parse("FREQ=MONTHLY").unwrap();
        let v = r.expand(d("2027-01-31"), d("2027-01-01"), d("2027-05-31"), &[], 100);
        assert_eq!(ds(&v), ["2027-01-31", "2027-03-31", "2027-05-31"]);
        let r = Rule::parse("FREQ=MONTHLY;BYMONTHDAY=-1").unwrap();
        let v = r.expand(d("2027-01-31"), d("2027-01-01"), d("2027-04-30"), &[], 100);
        assert_eq!(ds(&v), ["2027-01-31", "2027-02-28", "2027-03-31", "2027-04-30"]);
    }

    #[test]
    fn monthly_nth_weekday_and_setpos() {
        let r = Rule::parse("FREQ=MONTHLY;BYDAY=2TU").unwrap();
        let v = r.expand(d("2026-12-08"), d("2026-12-01"), d("2027-02-28"), &[], 100);
        assert_eq!(ds(&v), ["2026-12-08", "2027-01-12", "2027-02-09"]);
        let r = Rule::parse("FREQ=MONTHLY;BYDAY=-1FR").unwrap();
        let v = r.expand(d("2026-12-25"), d("2026-12-01"), d("2027-01-31"), &[], 100);
        assert_eq!(ds(&v), ["2026-12-25", "2027-01-29"]);
        // Last weekday of the month.
        let r = Rule::parse("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1").unwrap();
        let v = r.expand(d("2026-12-31"), d("2026-12-01"), d("2027-02-28"), &[], 100);
        assert_eq!(ds(&v), ["2026-12-31", "2027-01-29", "2027-02-26"]);
    }

    #[test]
    fn yearly_and_leap_days() {
        let r = Rule::parse("FREQ=YEARLY").unwrap();
        let v = r.expand(d("2024-02-29"), d("2024-01-01"), d("2032-12-31"), &[], 100);
        assert_eq!(ds(&v), ["2024-02-29", "2028-02-29", "2032-02-29"]);
        let r = Rule::parse("FREQ=YEARLY;BYMONTH=11;BYDAY=4TH").unwrap();
        let v = r.expand(d("2026-11-26"), d("2026-01-01"), d("2028-12-31"), &[], 100);
        assert_eq!(ds(&v), ["2026-11-26", "2027-11-25", "2028-11-23"]);
    }

    #[test]
    fn exdates_count_towards_count() {
        let r = Rule::parse("FREQ=DAILY;COUNT=3").unwrap();
        let v = r.expand(d("2026-12-01"), d("2026-12-01"), far(), &[d("2026-12-02")], 100);
        assert_eq!(ds(&v), ["2026-12-01", "2026-12-03"]);
    }

    #[test]
    fn impossible_rules_terminate() {
        let r = Rule::parse("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30").unwrap();
        let v = r.expand(d("2026-01-01"), d("2026-01-01"), far(), &[], 100);
        assert_eq!(ds(&v), ["2026-01-01"]);
    }

    #[test]
    fn round_trip_and_json() {
        let s = "FREQ=WEEKLY;INTERVAL=2;UNTIL=20270101;BYDAY=MO,-1FR;BYYEARDAY=3";
        let r = Rule::parse(s).unwrap();
        assert_eq!(r.to_rrule(), s);
        let j = serde_json::json!({"freq":"monthly","interval":"3","byday":"2TU","count":5});
        let r = Rule::from_json(&j).unwrap();
        assert_eq!(r.to_rrule(), "FREQ=MONTHLY;INTERVAL=3;COUNT=5;BYDAY=2TU");
        assert!(Rule::parse("FREQ=HOURLY").is_err());
        assert_eq!(Rule::from_json(&serde_json::json!("weekly")).unwrap().anchored(d("2026-12-05")).to_rrule(), "FREQ=WEEKLY;BYDAY=SA");
    }

    #[test]
    fn last_date_and_count_before() {
        let r = Rule::parse("FREQ=WEEKLY;COUNT=3").unwrap().anchored(d("2026-12-01"));
        assert_eq!(r.last_date(d("2026-12-01")), Some(d("2026-12-15")));
        assert_eq!(r.count_before(d("2026-12-01"), d("2026-12-15")), 2);
        assert_eq!(Rule::parse("FREQ=DAILY").unwrap().last_date(d("2026-12-01")), None);
    }
}
