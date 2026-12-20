//! iCalendar (RFC 5545) reading and writing.
//!
//! Reading turns VEVENTs into the plugin's model: local wall-clock dates and
//! times (UTC values and TZID values with a VTIMEZONE are converted to the
//! system zone; a TZID without a VTIMEZONE is read as local time), RRULE,
//! EXDATE, RECURRENCE-ID overrides and VALARM reminders (minutes before the
//! start). Writing produces one VCALENDAR with a VTIMEZONE for the system
//! zone (derived from its observed offsets), so other clients see the same
//! wall-clock times across daylight saving changes.

use std::collections::HashMap;

use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc};

use crate::date::{add_days, fmt_date, parse_date, time_minutes};
use crate::rrule::{weekday_code, Rule};
use crate::store::Event;

/* ── Lines and properties ──────────────────────────────────── */

/// Unfold continuation lines (a leading space or tab continues the previous).
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if (line.starts_with(' ') || line.starts_with('\t')) && !out.is_empty() {
            out.last_mut().expect("line").push_str(&line[1..]);
        } else if !line.is_empty() {
            out.push(line.to_string());
        }
    }
    out
}

#[derive(Debug, Clone)]
struct Prop {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Prop {
    fn param(&self, key: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
    }
}

fn parse_prop(line: &str) -> Option<Prop> {
    // The name and parameters end at the first ':' outside quotes.
    let mut in_quote = false;
    let mut split = None;
    for (i, ch) in line.char_indices() {
        match ch {
            '"' => in_quote = !in_quote,
            ':' if !in_quote => {
                split = Some(i);
                break;
            }
            _ => {}
        }
    }
    let i = split?;
    let (head, value) = (&line[..i], &line[i + 1..]);
    let mut parts = Vec::new();
    let mut cur = String::new();
    in_quote = false;
    for ch in head.chars() {
        match ch {
            '"' => in_quote = !in_quote,
            ';' if !in_quote => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(ch),
        }
    }
    parts.push(cur);
    let name = parts.first()?.trim().to_ascii_uppercase();
    let params = parts[1..]
        .iter()
        .filter_map(|p| p.split_once('=').map(|(k, v)| (k.trim().to_ascii_uppercase(), v.trim().to_string())))
        .collect();
    Some(Prop { name, params, value: value.to_string() })
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
}

/// A tree of components (VCALENDAR > VEVENT > VALARM ...).
#[derive(Debug, Clone, Default)]
struct Component {
    name: String,
    props: Vec<Prop>,
    children: Vec<Component>,
}

impl Component {
    fn get(&self, name: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.name == name)
    }
    fn all(&self, name: &str) -> impl Iterator<Item = &Prop> {
        let name = name.to_string();
        self.props.iter().filter(move |p| p.name == name)
    }
}

fn parse_components(text: &str) -> Vec<Component> {
    let mut stack: Vec<Component> = Vec::new();
    let mut roots = Vec::new();
    for line in unfold(text) {
        let Some(p) = parse_prop(&line) else { continue };
        if p.name == "BEGIN" {
            stack.push(Component { name: p.value.trim().to_ascii_uppercase(), ..Default::default() });
        } else if p.name == "END" {
            if let Some(c) = stack.pop() {
                match stack.last_mut() {
                    Some(parent) => parent.children.push(c),
                    None => roots.push(c),
                }
            }
        } else if let Some(c) = stack.last_mut() {
            c.props.push(p);
        }
    }
    // An unterminated file still yields what it holds.
    while let Some(c) = stack.pop() {
        match stack.last_mut() {
            Some(parent) => parent.children.push(c),
            None => roots.push(c),
        }
    }
    roots
}

/* ── Time zones ────────────────────────────────────────────── */

#[derive(Debug, Clone)]
struct Observance {
    offset_from: i32,
    offset_to: i32,
    start: NaiveDateTime,
    rule: Option<Rule>,
    rdates: Vec<NaiveDateTime>,
}

#[derive(Debug, Clone, Default)]
struct VTimezone {
    observances: Vec<Observance>,
}

fn parse_offset(s: &str) -> Option<i32> {
    let t = s.trim();
    let (sign, rest) = match t.chars().next()? {
        '+' => (1, &t[1..]),
        '-' => (-1, &t[1..]),
        _ => (1, t),
    };
    if rest.len() < 4 {
        return None;
    }
    let h: i32 = rest[0..2].parse().ok()?;
    let m: i32 = rest[2..4].parse().ok()?;
    let s: i32 = if rest.len() >= 6 { rest[4..6].parse().ok()? } else { 0 };
    Some(sign * (h * 3600 + m * 60 + s))
}

fn parse_naive(value: &str) -> Option<(NaiveDate, Option<NaiveTime>, bool)> {
    let v = value.trim();
    let utc = v.ends_with('Z') || v.ends_with('z');
    let v = v.trim_end_matches(['Z', 'z']);
    let (d, t) = match v.split_once(['T', 't']) {
        Some((d, t)) => (d, Some(t)),
        None => (v, None),
    };
    let date = NaiveDate::parse_from_str(d, "%Y%m%d").ok()?;
    let time = match t {
        Some(t) if t.len() >= 4 => {
            let h: u32 = t[0..2].parse().ok()?;
            let m: u32 = t[2..4].parse().ok()?;
            let s: u32 = if t.len() >= 6 { t[4..6].parse().unwrap_or(0) } else { 0 };
            Some(NaiveTime::from_hms_opt(h.min(23), m.min(59), s.min(59))?)
        }
        _ => None,
    };
    Some((date, time, utc))
}

impl VTimezone {
    fn from_component(c: &Component) -> VTimezone {
        let mut tz = VTimezone::default();
        for o in c.children.iter().filter(|o| o.name == "STANDARD" || o.name == "DAYLIGHT") {
            let Some(to) = o.get("TZOFFSETTO").and_then(|p| parse_offset(&p.value)) else { continue };
            let from = o.get("TZOFFSETFROM").and_then(|p| parse_offset(&p.value)).unwrap_or(to);
            let start = o
                .get("DTSTART")
                .and_then(|p| parse_naive(&p.value))
                .map(|(d, t, _)| d.and_time(t.unwrap_or(NaiveTime::MIN)))
                .unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap().and_time(NaiveTime::MIN));
            let rule = o.get("RRULE").and_then(|p| Rule::parse(&p.value).ok());
            let rdates = o
                .all("RDATE")
                .flat_map(|p| p.value.split(',').map(String::from).collect::<Vec<_>>())
                .filter_map(|v| parse_naive(&v).map(|(d, t, _)| d.and_time(t.unwrap_or(start.time()))))
                .collect();
            tz.observances.push(Observance { offset_from: from, offset_to: to, start, rule, rdates });
        }
        tz
    }

    /// UTC offset (seconds) in force at a local wall-clock moment.
    fn offset_at(&self, local: NaiveDateTime) -> Option<i32> {
        let mut best: Option<(NaiveDateTime, i32)> = None;
        let window_from = NaiveDate::from_ymd_opt(local.year() - 1, 1, 1)?;
        for o in &self.observances {
            let mut onsets: Vec<NaiveDateTime> = vec![o.start];
            if let Some(rule) = &o.rule {
                for d in rule.expand(o.start.date(), window_from, local.date(), &[], 500) {
                    onsets.push(d.and_time(o.start.time()));
                }
            }
            onsets.extend(o.rdates.iter().copied());
            for t in onsets {
                if t <= local && best.is_none_or(|(b, _)| t > b) {
                    best = Some((t, o.offset_to));
                }
            }
        }
        best.map(|(_, off)| off).or_else(|| {
            self.observances.iter().min_by_key(|o| o.start).map(|o| o.offset_from)
        })
    }
}

/// The system's IANA zone name ("Europe/Rome"), when it can be told.
pub fn local_tz_name() -> Option<String> {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim().trim_start_matches(':');
        if tz.contains('/') && !tz.starts_with('/') {
            return Some(tz.to_string());
        }
    }
    iana_time_zone::get_timezone().ok().filter(|n| !n.is_empty() && n != "UTC" && n != "Etc/UTC")
}

/// Convert a DATE / DATE-TIME property to the local wall clock.
fn to_local(p: &Prop, zones: &HashMap<String, VTimezone>) -> Option<(NaiveDate, Option<NaiveTime>)> {
    let (date, time, utc) = parse_naive(p.value.split(',').next().unwrap_or(""))?;
    let Some(time) = time else { return Some((date, None)) };
    let ndt = date.and_time(time);
    if utc {
        let local = Utc.from_utc_datetime(&ndt).with_timezone(&Local).naive_local();
        return Some((local.date(), Some(local.time())));
    }
    if let Some(tzid) = p.param("TZID") {
        let tzid = tzid.trim_matches('"');
        if let Some(tz) = zones.get(tzid) {
            if let Some(off) = tz.offset_at(ndt) {
                let utc = ndt - Duration::seconds(off as i64);
                let local = Utc.from_utc_datetime(&utc).with_timezone(&Local).naive_local();
                return Some((local.date(), Some(local.time())));
            }
        }
    }
    // Floating time, or a zone without a definition: local wall clock.
    Some((date, Some(time)))
}

fn hhmm(t: NaiveTime) -> String {
    format!("{:02}:{:02}", t.hour(), t.minute())
}

/// `[+-]P[nW][nD][T[nH][nM][nS]]` in seconds.
fn parse_duration(s: &str) -> Option<i64> {
    let t = s.trim();
    let (sign, rest) = match t.chars().next()? {
        '-' => (-1, &t[1..]),
        '+' => (1, &t[1..]),
        _ => (1, t),
    };
    let rest = rest.strip_prefix(['P', 'p'])?;
    let mut total = 0i64;
    let mut num = String::new();
    let mut in_time = false;
    for ch in rest.chars() {
        match ch.to_ascii_uppercase() {
            'T' => in_time = true,
            c if c.is_ascii_digit() => num.push(c),
            unit => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                total += n * match (unit, in_time) {
                    ('W', _) => 604_800,
                    ('D', _) => 86_400,
                    ('H', true) => 3600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
            }
        }
    }
    Some(sign * total)
}

/* ── Reading ───────────────────────────────────────────────── */

/// A VEVENT in the plugin's terms (before it gets ids and a calendar).
#[derive(Debug, Clone, Default)]
pub struct IcsEvent {
    pub uid: String,
    pub title: String,
    pub description: String,
    pub location: String,
    pub date: String,
    pub end_date: String,
    pub start_time: String,
    pub end_time: String,
    pub all_day: bool,
    pub rrule: String,
    pub exdates: Vec<String>,
    pub recurrence_id: String,
    pub reminders: Vec<i64>,
    pub sequence: i64,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Default)]
pub struct IcsCalendar {
    pub name: Option<String>,
    pub color: Option<String>,
    pub events: Vec<IcsEvent>,
    /// VEVENTs that could not be read (no start, bad dates).
    pub skipped: usize,
}

pub fn parse(text: &str) -> IcsCalendar {
    let roots = parse_components(text);
    let mut cal = IcsCalendar::default();
    let mut zones: HashMap<String, VTimezone> = HashMap::new();
    let mut vevents = Vec::new();
    // A bare VEVENT (no VCALENDAR around it) is accepted too.
    for root in &roots {
        if root.name == "VCALENDAR" {
            if cal.name.is_none() {
                cal.name = root.get("X-WR-CALNAME").map(|p| unescape(&p.value)).filter(|n| !n.trim().is_empty());
            }
            if cal.color.is_none() {
                cal.color = root
                    .get("X-APPLE-CALENDAR-COLOR")
                    .or_else(|| root.get("COLOR"))
                    .map(|p| p.value.trim().to_string());
            }
            for c in &root.children {
                match c.name.as_str() {
                    "VTIMEZONE" => {
                        if let Some(id) = c.get("TZID") {
                            zones.insert(id.value.trim().to_string(), VTimezone::from_component(c));
                        }
                    }
                    "VEVENT" => vevents.push(c.clone()),
                    _ => {}
                }
            }
        } else if root.name == "VEVENT" {
            vevents.push(root.clone());
        }
    }
    for v in &vevents {
        match read_vevent(v, &zones) {
            Some(e) => cal.events.push(e),
            None => cal.skipped += 1,
        }
    }
    cal
}

fn read_vevent(v: &Component, zones: &HashMap<String, VTimezone>) -> Option<IcsEvent> {
    let start_p = v.get("DTSTART")?;
    let (sd, st) = to_local(start_p, zones)?;
    let all_day = st.is_none() || start_p.param("VALUE").is_some_and(|x| x.eq_ignore_ascii_case("DATE"));
    let mut e = IcsEvent {
        uid: v.get("UID").map(|p| p.value.trim().to_string()).filter(|u| !u.is_empty())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        title: v.get("SUMMARY").map(|p| unescape(&p.value)).unwrap_or_default(),
        description: v.get("DESCRIPTION").map(|p| unescape(&p.value)).unwrap_or_default(),
        location: v.get("LOCATION").map(|p| unescape(&p.value)).unwrap_or_default(),
        date: fmt_date(sd),
        all_day,
        sequence: v.get("SEQUENCE").and_then(|p| p.value.trim().parse().ok()).unwrap_or(0),
        cancelled: v.get("STATUS").is_some_and(|p| p.value.trim().eq_ignore_ascii_case("CANCELLED")),
        ..Default::default()
    };
    if e.title.trim().is_empty() {
        e.title = "(untitled)".into();
    }
    let start_dt = sd.and_time(st.unwrap_or(NaiveTime::MIN));
    if !all_day {
        e.start_time = hhmm(st.unwrap_or(NaiveTime::MIN));
    }
    // The end: DTEND (exclusive for dates) or DURATION.
    let end_dt: Option<NaiveDateTime> = if let Some(p) = v.get("DTEND") {
        to_local(p, zones).map(|(d, t)| d.and_time(t.unwrap_or(NaiveTime::MIN)))
    } else {
        v.get("DURATION").and_then(|p| parse_duration(&p.value)).map(|secs| start_dt + Duration::seconds(secs))
    };
    if all_day {
        let last = end_dt
            .map(|e| e.date())
            .filter(|d| *d > sd)
            .and_then(|d| d.pred_opt())
            .unwrap_or(sd);
        e.end_date = fmt_date(last);
    } else {
        match end_dt.filter(|e| *e > start_dt) {
            Some(end) => {
                // Ending exactly at midnight belongs to the day before.
                if end.time() == NaiveTime::MIN && end.date() > sd {
                    let prev = end.date().pred_opt().unwrap_or(sd);
                    e.end_date = fmt_date(prev);
                    e.end_time = "23:59".into();
                } else {
                    e.end_date = fmt_date(end.date());
                    e.end_time = hhmm(end.time());
                }
            }
            None => e.end_date = e.date.clone(),
        }
    }
    if let Some(p) = v.get("RRULE") {
        if let Ok(rule) = Rule::parse(&p.value) {
            e.rrule = rule.anchored(sd).to_rrule();
        }
    }
    for p in v.all("EXDATE") {
        for part in p.value.split(',') {
            let single = Prop { name: p.name.clone(), params: p.params.clone(), value: part.to_string() };
            if let Some((d, _)) = to_local(&single, zones) {
                e.exdates.push(fmt_date(d));
            }
        }
    }
    e.exdates.sort();
    e.exdates.dedup();
    if let Some(p) = v.get("RECURRENCE-ID") {
        if let Some((d, _)) = to_local(p, zones) {
            e.recurrence_id = fmt_date(d);
        }
    }
    for a in v.children.iter().filter(|c| c.name == "VALARM") {
        let Some(t) = a.get("TRIGGER") else { continue };
        let minutes = if t.param("VALUE").is_some_and(|x| x.eq_ignore_ascii_case("DATE-TIME")) {
            to_local(t, zones).map(|(d, tm)| (start_dt - d.and_time(tm.unwrap_or(NaiveTime::MIN))).num_minutes())
        } else {
            parse_duration(&t.value).map(|secs| -secs / 60)
        };
        if let Some(m) = minutes.filter(|m| (0..=crate::store::MAX_REMINDER_MINUTES).contains(m)) {
            if !e.reminders.contains(&m) {
                e.reminders.push(m);
            }
        }
    }
    e.reminders.sort_unstable();
    Some(e)
}

/* ── Writing ───────────────────────────────────────────────── */

/// Fold a content line at 75 octets without splitting a UTF-8 sequence.
fn fold(line: &str, out: &mut String) {
    let mut count = 0;
    for ch in line.chars() {
        let len = ch.len_utf8();
        if count + len > 75 {
            out.push_str("\r\n ");
            count = 1;
        }
        out.push(ch);
        count += len;
    }
    out.push_str("\r\n");
}

/// The system zone as a VTIMEZONE: the offsets observed this year, with
/// the daylight saving changes as yearly rules (nth or last weekday).
fn local_vtimezone(tzid: &str) -> String {
    let year = Local::now().year();
    let offset_at = |ts: i64| -> i32 {
        Local.timestamp_opt(ts, 0).single().map(|t| t.offset().local_minus_utc()).unwrap_or(0)
    };
    let jan1 = Utc.with_ymd_and_hms(year, 1, 1, 0, 0, 0).single().map(|t| t.timestamp()).unwrap_or(0);
    let mut transitions = Vec::new();
    let mut prev = offset_at(jan1);
    let day = 86_400;
    for d in 1..=366 {
        let ts = jan1 + d * day;
        let off = offset_at(ts);
        if off != prev {
            // Narrow down to the minute within that day.
            let (mut lo, mut hi) = (ts - day, ts);
            while hi - lo > 60 {
                let mid = (lo + hi) / 2;
                if offset_at(mid) == prev { lo = mid } else { hi = mid }
            }
            transitions.push((hi, prev, off));
            prev = off;
        }
    }
    let fmt_off = |s: i32| {
        let sign = if s < 0 { '-' } else { '+' };
        let a = s.abs();
        format!("{sign}{:02}{:02}", a / 3600, (a % 3600) / 60)
    };
    let mut out = String::new();
    out.push_str(&format!("BEGIN:VTIMEZONE\r\nTZID:{tzid}\r\n"));
    if transitions.is_empty() {
        let off = fmt_off(prev);
        out.push_str(&format!(
            "BEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:{off}\r\nTZOFFSETTO:{off}\r\nEND:STANDARD\r\n"
        ));
    } else {
        for (ts, from, to) in transitions {
            // The onset in the local time before the change.
            let local = Utc.timestamp_opt(ts + from as i64, 0).single().map(|t| t.naive_utc()).unwrap_or_default();
            let d = local.date();
            let dim = crate::rrule::days_in_month(d.year(), d.month());
            let nth = if d.day() + 7 > dim { -1 } else { ((d.day() - 1) / 7 + 1) as i32 };
            let kind = if to > from { "DAYLIGHT" } else { "STANDARD" };
            // DTSTART is the rule's first onset, in 1970.
            let first: Vec<NaiveDate> = (1..=crate::rrule::days_in_month(1970, d.month()))
                .filter_map(|day| NaiveDate::from_ymd_opt(1970, d.month(), day))
                .filter(|x| x.weekday() == d.weekday())
                .collect();
            let onset = if nth < 0 { first.last() } else { first.get(nth as usize - 1) }
                .copied()
                .unwrap_or(d);
            out.push_str(&format!(
                "BEGIN:{kind}\r\nDTSTART:1970{:02}{:02}T{:02}{:02}00\r\nRRULE:FREQ=YEARLY;BYMONTH={};BYDAY={}{}\r\nTZOFFSETFROM:{}\r\nTZOFFSETTO:{}\r\nEND:{kind}\r\n",
                onset.month(),
                onset.day(),
                local.hour(),
                local.minute(),
                d.month(),
                nth,
                weekday_code(d.weekday()),
                fmt_off(from),
                fmt_off(to),
            ));
        }
    }
    out.push_str("END:VTIMEZONE\r\n");
    out
}

/// How dated values are written.
struct Writer {
    tzid: Option<String>,
}

impl Writer {
    fn date_prop(&self, name: &str, date: &str, time: Option<&str>) -> String {
        let compact = date.replace('-', "");
        match time.filter(|t| !t.is_empty()) {
            None => format!("{name};VALUE=DATE:{compact}"),
            Some(t) => {
                let hm = t.replace(':', "");
                match &self.tzid {
                    Some(z) => format!("{name};TZID={z}:{compact}T{hm}00"),
                    None => format!("{name}:{compact}T{hm}00"),
                }
            }
        }
    }

    /// RFC 5545: with a DATE-TIME start, UNTIL is a UTC date-time.
    fn rrule(&self, ev: &Event) -> String {
        let Ok(mut rule) = Rule::parse(&ev.rrule) else { return ev.rrule.clone() };
        let until = rule.until.take();
        let mut s = rule.to_rrule();
        if let Some(u) = until {
            let value = if ev.all_day || ev.start_time.is_empty() {
                u.format("%Y%m%d").to_string()
            } else {
                let end_of_day = crate::date::local_timestamp(u, 24 * 60 - 1).unwrap_or(0);
                Utc.timestamp_opt(end_of_day + 59, 0)
                    .single()
                    .map(|t| t.format("%Y%m%dT%H%M%SZ").to_string())
                    .unwrap_or_else(|| u.format("%Y%m%d").to_string())
            };
            s.push_str(&format!(";UNTIL={value}"));
        }
        s
    }

    fn vevent(&self, ev: &Event, master: Option<&Event>, out: &mut String) {
        let mut lines = vec!["BEGIN:VEVENT".to_string()];
        lines.push(format!("UID:{}", if ev.uid.is_empty() { &ev.id } else { &ev.uid }));
        lines.push(format!("DTSTAMP:{}", Utc::now().format("%Y%m%dT%H%M%SZ")));
        let timed = !ev.all_day && !ev.start_time.is_empty();
        lines.push(self.date_prop("DTSTART", &ev.date, timed.then_some(ev.start_time.as_str())));
        if timed {
            if !ev.end_time.is_empty() {
                lines.push(self.date_prop("DTEND", &ev.end_date, Some(&ev.end_time)));
            } else if ev.end_date != ev.date {
                lines.push(self.date_prop("DTEND", &ev.end_date, Some("23:59")));
            }
        } else {
            let end = add_days(&ev.end_date, 1).unwrap_or_else(|| ev.end_date.clone());
            lines.push(self.date_prop("DTEND", &end, None));
        }
        if ev.is_master() {
            lines.push(format!("RRULE:{}", self.rrule(ev)));
            for d in &ev.exdates {
                lines.push(self.date_prop("EXDATE", d, timed.then_some(ev.start_time.as_str())));
            }
        }
        if let Some(m) = master {
            let mt = !m.all_day && !m.start_time.is_empty();
            lines.push(self.date_prop("RECURRENCE-ID", &ev.recurrence_id, mt.then_some(m.start_time.as_str())));
        }
        lines.push(format!("SUMMARY:{}", escape(&ev.title)));
        if !ev.description.is_empty() {
            lines.push(format!("DESCRIPTION:{}", escape(&ev.description)));
        }
        if !ev.location.is_empty() {
            lines.push(format!("LOCATION:{}", escape(&ev.location)));
        }
        lines.push(format!("SEQUENCE:{}", ev.sequence.max(0)));
        for m in &ev.reminders {
            lines.push("BEGIN:VALARM".into());
            lines.push("ACTION:DISPLAY".into());
            lines.push(format!("DESCRIPTION:{}", escape(&ev.title)));
            lines.push(if *m == 0 { "TRIGGER:PT0S".into() } else { format!("TRIGGER:-PT{m}M") });
            lines.push("END:VALARM".into());
        }
        lines.push("END:VEVENT".into());
        for l in lines {
            fold(&l, out);
        }
    }
}

/// Write events as one VCALENDAR. Overrides are written after their master
/// (same UID, RECURRENCE-ID); a lone override is written as it is.
pub fn serialize(name: Option<&str>, events: &[Event]) -> String {
    let tzid = local_tz_name();
    let any_timed = events.iter().any(|e| !e.all_day && !e.start_time.is_empty());
    let writer = Writer { tzid: if any_timed { tzid.clone() } else { None } };
    let mut out = String::new();
    for l in ["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//LiteAura//Calendar//EN", "CALSCALE:GREGORIAN"] {
        fold(l, &mut out);
    }
    if let Some(n) = name {
        fold(&format!("X-WR-CALNAME:{}", escape(n)), &mut out);
    }
    if let Some(z) = &writer.tzid {
        out.push_str(&local_vtimezone(z));
    }
    let by_id: HashMap<&str, &Event> = events.iter().map(|e| (e.id.as_str(), e)).collect();
    for ev in events.iter().filter(|e| !e.is_override()) {
        writer.vevent(ev, None, &mut out);
        for o in events.iter().filter(|o| o.parent_id == ev.id) {
            writer.vevent(o, Some(ev), &mut out);
        }
    }
    for o in events.iter().filter(|o| o.is_override() && !by_id.contains_key(o.parent_id.as_str())) {
        // Without its master an override can still say which date it
        // replaces; its own start stands in for the master's time.
        writer.vevent(o, Some(o), &mut out);
    }
    fold("END:VCALENDAR", &mut out);
    out
}

/// Turn parsed VEVENTs into rows of `calendar_id`, overrides linked to their
/// master by UID. Cancelled overrides become exdates of their master.
pub fn to_rows(user_id: &str, calendar_id: &str, events: &[IcsEvent]) -> Vec<Event> {
    let mut rows: Vec<Event> = Vec::new();
    let mut masters: HashMap<String, usize> = HashMap::new();
    let mut cancelled: Vec<(String, String)> = Vec::new();
    for e in events.iter().filter(|e| e.recurrence_id.is_empty() && sane(e)) {
        if e.cancelled || masters.contains_key(&e.uid) {
            continue;
        }
        let id = uuid::Uuid::new_v4().to_string();
        masters.insert(e.uid.clone(), rows.len());
        rows.push(row_from(user_id, calendar_id, e, id, String::new()));
    }
    for e in events.iter().filter(|e| !e.recurrence_id.is_empty() && sane(e)) {
        let parent = masters.get(&e.uid).map(|&i| rows[i].id.clone()).unwrap_or_default();
        if e.cancelled {
            cancelled.push((e.uid.clone(), e.recurrence_id.clone()));
            continue;
        }
        // A RECURRENCE-ID that the series does not have is still kept: as an
        // override when the master exists, as a plain event otherwise.
        let id = uuid::Uuid::new_v4().to_string();
        rows.push(row_from(user_id, calendar_id, e, id, parent));
    }
    for (uid, rid) in cancelled {
        if let Some(&i) = masters.get(&uid) {
            if !rows[i].exdates.contains(&rid) {
                rows[i].exdates.push(rid);
                rows[i].exdates.sort();
            }
        }
    }
    rows
}

fn row_from(user_id: &str, calendar_id: &str, e: &IcsEvent, id: String, parent_id: String) -> Event {
    let is_override = !parent_id.is_empty();
    Event {
        id,
        user_id: user_id.to_string(),
        calendar_id: calendar_id.to_string(),
        title: e.title.chars().take(200).collect(),
        description: e.description.chars().take(4000).collect(),
        location: e.location.chars().take(500).collect(),
        date: e.date.clone(),
        end_date: if e.end_date.is_empty() { e.date.clone() } else { e.end_date.clone() },
        start_time: e.start_time.clone(),
        end_time: e.end_time.clone(),
        all_day: e.all_day,
        rrule: if is_override { String::new() } else { e.rrule.clone() },
        exdates: if is_override { Vec::new() } else { e.exdates.clone() },
        recurrence_id: if is_override { e.recurrence_id.clone() } else { String::new() },
        parent_id,
        reminders: e.reminders.clone(),
        uid: e.uid.clone(),
        sequence: e.sequence,
        href: String::new(),
        etag: String::new(),
        dirty: false,
    }
}

/// A safe file name for an export.
pub fn file_name(title: &str) -> String {
    let base: String = title
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '-' })
        .collect::<String>()
        .trim()
        .chars()
        .take(80)
        .collect();
    format!("{}.ics", if base.is_empty() { "calendar".to_string() } else { base })
}

/// Validate dates written by other tools: keep `time_minutes` consistent.
pub fn sane(e: &IcsEvent) -> bool {
    parse_date(&e.date).is_some()
        && parse_date(&e.end_date).is_some()
        && (e.start_time.is_empty() || time_minutes(&e.start_time).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_events_alarms_recurrence_and_overrides() {
        let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:Team\r\n\
BEGIN:VEVENT\r\nUID:abc\r\nDTSTART:20261207T090000\r\nDTEND:20261207T100000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO\r\n\
EXDATE:20261214T090000\r\nSUMMARY:Stand\\, up\r\nDESCRIPTION:line1\\nline2\r\nBEGIN:VALARM\r\nTRIGGER:-PT15M\r\nACTION:DISPLAY\r\nEND:VALARM\r\n\
BEGIN:VALARM\r\nTRIGGER:-P1D\r\nEND:VALARM\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:abc\r\nRECURRENCE-ID:20261221T090000\r\nDTSTART:20261221T110000\r\nDTEND:20261221T120000\r\nSUMMARY:Late\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:trip\r\nDTSTART;VALUE=DATE:20261230\r\nDTEND;VALUE=DATE:20270103\r\nSUMMARY:Trip with a very long title that has to be folded across \r\n several lines\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";
        let cal = parse(text);
        assert_eq!(cal.name.as_deref(), Some("Team"));
        assert_eq!(cal.events.len(), 3);
        let m = &cal.events[0];
        assert_eq!((m.title.as_str(), m.date.as_str(), m.start_time.as_str(), m.end_time.as_str()), ("Stand, up", "2026-12-07", "09:00", "10:00"));
        assert_eq!(m.description, "line1\nline2");
        assert_eq!(m.rrule, "FREQ=WEEKLY;BYDAY=MO");
        assert_eq!(m.exdates, ["2026-12-14"]);
        assert_eq!(m.reminders, [15, 1440]);
        assert_eq!(cal.events[1].recurrence_id, "2026-12-21");
        let trip = &cal.events[2];
        assert!(trip.all_day);
        assert_eq!((trip.date.as_str(), trip.end_date.as_str()), ("2026-12-30", "2027-01-02"));
        assert!(trip.title.ends_with("across several lines"));
    }

    #[test]
    fn vtimezone_offsets_convert() {
        // A zone fixed at +05:00 (no DST): 09:00 there is 04:00 UTC.
        let text = "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:Test/Zone\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\n\
TZOFFSETFROM:+0500\r\nTZOFFSETTO:+0500\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
BEGIN:VEVENT\r\nUID:z\r\nDTSTART;TZID=Test/Zone:20261207T090000\r\nDURATION:PT1H30M\r\nSUMMARY:Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let cal = parse(text);
        let e = &cal.events[0];
        let utc = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap().and_hms_opt(4, 0, 0).unwrap();
        let local = Utc.from_utc_datetime(&utc).with_timezone(&Local).naive_local();
        assert_eq!(e.start_time, hhmm(local.time()));
        assert_eq!(e.date, fmt_date(local.date()));
        let end = local + Duration::minutes(90);
        assert_eq!(e.end_time, hhmm(end.time()));
    }

    #[test]
    fn dst_rules_pick_the_right_offset() {
        let text = "BEGIN:VTIMEZONE\r\nTZID:Europe/Rome\r\n\
BEGIN:DAYLIGHT\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nDTSTART:19700329T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nEND:DAYLIGHT\r\n\
BEGIN:STANDARD\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nDTSTART:19701025T030000\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";
        let roots = parse_components(text);
        let tz = VTimezone::from_component(&roots[0]);
        let at = |s: &str| tz.offset_at(NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap());
        assert_eq!(at("2026-07-01 12:00"), Some(7200));
        assert_eq!(at("2026-12-01 12:00"), Some(3600));
        assert_eq!(at("2026-03-29 01:00"), Some(3600));
        assert_eq!(at("2026-03-29 03:00"), Some(7200));
    }

    #[test]
    fn round_trip() {
        let master = Event {
            id: "m".into(),
            uid: "m".into(),
            title: "Gym; cardio, legs".into(),
            date: "2026-12-07".into(),
            end_date: "2026-12-07".into(),
            start_time: "18:00".into(),
            end_time: "19:00".into(),
            rrule: "FREQ=WEEKLY;UNTIL=20270131;BYDAY=MO".into(),
            exdates: vec!["2026-12-14".into()],
            reminders: vec![0, 30],
            ..Default::default()
        };
        let ov = Event {
            id: "o".into(),
            uid: "m".into(),
            parent_id: "m".into(),
            recurrence_id: "2026-12-21".into(),
            title: "Gym later".into(),
            date: "2026-12-21".into(),
            end_date: "2026-12-21".into(),
            start_time: "20:00".into(),
            end_time: "21:00".into(),
            ..Default::default()
        };
        let allday = Event {
            id: "a".into(),
            uid: "a".into(),
            title: "Holiday".into(),
            date: "2026-12-24".into(),
            end_date: "2026-12-26".into(),
            all_day: true,
            ..Default::default()
        };
        let text = serialize(Some("Mine"), &[master, ov, allday]);
        assert!(text.lines().all(|l| l.len() <= 76));
        let cal = parse(&text);
        assert_eq!(cal.name.as_deref(), Some("Mine"));
        assert_eq!(cal.events.len(), 3);
        let m = &cal.events[0];
        assert_eq!(m.title, "Gym; cardio, legs");
        assert_eq!((m.start_time.as_str(), m.end_time.as_str()), ("18:00", "19:00"));
        assert_eq!(m.exdates, ["2026-12-14"]);
        assert_eq!(m.reminders, [0, 30]);
        let rule = Rule::parse(&m.rrule).unwrap();
        assert_eq!(rule.until, NaiveDate::from_ymd_opt(2027, 1, 31));
        assert_eq!(cal.events[1].recurrence_id, "2026-12-21");
        assert_eq!(cal.events[1].start_time, "20:00");
        assert_eq!((cal.events[2].date.as_str(), cal.events[2].end_date.as_str()), ("2026-12-24", "2026-12-26"));
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("-PT15M"), Some(-900));
        assert_eq!(parse_duration("P1DT2H"), Some(93_600));
        assert_eq!(parse_duration("-P1W"), Some(-604_800));
        assert_eq!(parse_duration("PT0S"), Some(0));
    }
}
