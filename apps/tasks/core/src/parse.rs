//! Quick add: natural-ish task text in English and Italian.
//!
//! "buy milk tomorrow 9am !high #shopping" becomes the title "buy milk", due
//! tomorrow at 09:00, high priority, in the "shopping" list. The parser walks
//! the words once; every phrase it recognises (a date, a time, a priority, a
//! list, a repeat rule, "remind me") is removed and the rest is the title.
//!
//! Recognised, in both languages:
//! - dates: today/oggi, tomorrow/domani, day after tomorrow/dopodomani,
//!   tonight/stasera, weekdays (lunedì…, "next friday", "venerdì prossimo"),
//!   next week/month/year, weekend, end of month/fine mese,
//!   "in 3 days"/"tra 3 giorni" (also hours and minutes), "25 dicembre",
//!   "dec 25", "2026-12-25", "25/12" (day first unless that cannot be);
//! - times: "9am", "9:30", "21:30", "at 9"/"alle 9", noon/mezzogiorno,
//!   midnight/mezzanotte, "domani sera", "alle 9 di sera";
//! - priority: "!", "!!", "!!!", "!low"/"!bassa", "!medium"/"!media",
//!   "!high"/"!alta", "!urgent"/"!urgente";
//! - list: "#name" (underscores read as spaces);
//! - repeat: daily/weekly/monthly/yearly, "every 2 weeks", "every monday",
//!   "ogni giorno", "ogni 2 settimane", "tutti i giorni", "ogni lunedì";
//! - reminder: "remind me to …", "ricordami di …".

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

use crate::dates::{clock_from, first_of_next_month, next_weekday};

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Parsed {
    pub title: String,
    pub due_date: Option<NaiveDate>,
    pub due_time: Option<NaiveTime>,
    pub priority: Option<i64>,
    pub list: Option<String>,
    pub repeat: Option<(&'static str, i64)>,
    /// The text asked for a reminder ("remind me", "ricordami").
    pub remind: bool,
}

struct Tok {
    raw: String,
    key: String,
}

/// Lowercase, fold Italian accents, drop surrounding punctuation.
fn fold(s: &str) -> String {
    let lower: String = s
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'á' => 'a',
            'è' | 'é' => 'e',
            'ì' | 'í' => 'i',
            'ò' | 'ó' => 'o',
            'ù' | 'ú' => 'u',
            '’' => '\'',
            c => c,
        })
        .collect();
    lower
        .trim_matches(|c: char| matches!(c, ',' | ';' | '?' | '"' | '(' | ')'))
        .trim_end_matches(['.', ':', '!'])
        .to_string()
}

fn weekday(k: &str) -> Option<u32> {
    Some(match k {
        "monday" | "mon" | "lunedi" => 0,
        "tuesday" | "tue" | "tues" | "martedi" => 1,
        "wednesday" | "wed" | "mercoledi" => 2,
        "thursday" | "thu" | "thur" | "thurs" | "giovedi" => 3,
        "friday" | "fri" | "venerdi" => 4,
        "saturday" | "sabato" => 5,
        "sunday" | "domenica" => 6,
        _ => return None,
    })
}

fn month(k: &str) -> Option<u32> {
    Some(match k {
        "january" | "jan" | "gennaio" | "gen" => 1,
        "february" | "feb" | "febbraio" => 2,
        "march" | "marzo" => 3,
        "april" | "apr" | "aprile" => 4,
        "may" | "maggio" | "mag" => 5,
        "june" | "jun" | "giugno" | "giu" => 6,
        "july" | "jul" | "luglio" | "lug" => 7,
        "august" | "aug" | "agosto" | "ago" => 8,
        "september" | "sep" | "sept" | "settembre" | "set" => 9,
        "october" | "oct" | "ottobre" | "ott" => 10,
        "november" | "nov" | "novembre" => 11,
        "december" | "dec" | "dicembre" | "dic" => 12,
        _ => return None,
    })
}

/// A small count: digits or a number word.
fn number(k: &str) -> Option<i64> {
    if let Ok(n) = k.parse::<i64>() {
        return (1..=999).contains(&n).then_some(n);
    }
    Some(match k {
        "a" | "an" | "one" | "un" | "uno" | "una" => 1,
        "two" | "due" => 2,
        "three" | "tre" => 3,
        "four" | "quattro" => 4,
        "five" | "cinque" => 5,
        "six" | "sei" => 6,
        "seven" | "sette" => 7,
        "eight" | "otto" => 8,
        "nine" | "nove" => 9,
        "ten" | "dieci" => 10,
        _ => return None,
    })
}

/// "25", "25th", "1st", "2nd", "3rd" as a day of the month.
fn day_number(k: &str) -> Option<u32> {
    let digits = k.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let suffix = &k[digits.len()..];
    if !matches!(suffix, "" | "st" | "nd" | "rd" | "th") || digits.is_empty() || digits.len() > 2 {
        return None;
    }
    let n: u32 = digits.parse().ok()?;
    (1..=31).contains(&n).then_some(n)
}

fn year_number(k: &str) -> Option<i32> {
    (k.len() == 4).then(|| k.parse::<i32>().ok()).flatten().filter(|y| (1970..=2200).contains(y))
}

enum Unit {
    Days(i64),
    Months(i64),
    Minutes(i64),
}

fn unit(k: &str) -> Option<Unit> {
    Some(match k {
        "day" | "days" | "giorno" | "giorni" => Unit::Days(1),
        "week" | "weeks" | "settimana" | "settimane" => Unit::Days(7),
        "month" | "months" | "mese" | "mesi" => Unit::Months(1),
        "year" | "years" | "anno" | "anni" => Unit::Months(12),
        "hour" | "hours" | "ora" | "ore" | "h" => Unit::Minutes(60),
        "minute" | "minutes" | "min" | "mins" | "minuto" | "minuti" => Unit::Minutes(1),
        _ => return None,
    })
}

fn hm(h: u32, m: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(h, m, 0).unwrap_or(NaiveTime::MIN)
}

/// A part of the day after a date or a time: "sera", "in the evening".
fn daypart_at(toks: &[Tok], i: usize) -> Option<(usize, NaiveTime)> {
    let key = |j: usize| toks.get(j).map(|t| t.key.as_str()).unwrap_or("");
    let lead = match (key(i), key(i + 1)) {
        ("in", "the") => 2,
        ("di", _) | ("del", _) | ("nel", _) | ("in", _) | ("della", _) | ("nella", _) => 1,
        _ => 0,
    };
    let time = match key(i + lead) {
        "morning" | "mattina" | "mattino" | "mattinata" => hm(9, 0),
        "afternoon" | "pomeriggio" => hm(15, 0),
        "evening" | "sera" | "serata" => hm(19, 0),
        "night" | "notte" => hm(21, 0),
        _ => return None,
    };
    Some((lead + 1, time))
}

struct Ctx {
    today: NaiveDate,
    now: NaiveDateTime,
}

/// A date phrase at `i`: (words used, date, time it implies).
fn date_at(c: &Ctx, toks: &[Tok], i: usize) -> Option<(usize, NaiveDate, Option<NaiveTime>)> {
    let key = |j: usize| toks.get(j).map(|t| t.key.as_str()).unwrap_or("");
    let today = c.today;
    let k = key(i);
    let plus = |n: i64| today + Duration::days(n);

    match (k, key(i + 1), key(i + 2)) {
        ("day", "after", "tomorrow") => return Some((3, plus(2), None)),
        ("this", "morning", _) => return Some((2, today, Some(hm(9, 0)))),
        ("this", "afternoon", _) => return Some((2, today, Some(hm(15, 0)))),
        ("this", "evening", _) => return Some((2, today, Some(hm(19, 0)))),
        ("end", "of", "month") | ("end", "of", "the") if k == "end" => {
            let n = if key(i + 2) == "the" && key(i + 3) == "month" { 4 } else if key(i + 2) == "month" { 3 } else { 0 };
            if n > 0 {
                return Some((n, first_of_next_month(today) - Duration::days(1), None));
            }
        }
        ("fine", "mese", _) => return Some((2, first_of_next_month(today) - Duration::days(1), None)),
        ("fine", "settimana", _) => return Some((2, next_weekday(today, 5, true), None)),
        _ => {}
    }

    match k {
        "today" | "oggi" => return Some((1, today, None)),
        "tomorrow" | "domani" | "tmrw" | "tmr" => return Some((1, plus(1), None)),
        "dopodomani" => return Some((1, plus(2), None)),
        "tonight" | "stasera" | "stanotte" => return Some((1, today, Some(hm(20, 0)))),
        "stamattina" | "stamani" => return Some((1, today, Some(hm(9, 0)))),
        "weekend" => return Some((1, next_weekday(today, 5, true), None)),
        _ => {}
    }

    // next / this / prossimo + weekday, week, month, year, weekend
    let strict = matches!(k, "next" | "prossimo" | "prossima" | "coming");
    let this = matches!(k, "this" | "questo" | "questa");
    if strict || this {
        let n = key(i + 1);
        if let Some(wd) = weekday(n) {
            return Some((2, next_weekday(today, wd, this), None));
        }
        if strict {
            match n {
                "week" | "settimana" => return Some((2, next_weekday(today, 0, false), None)),
                "month" | "mese" => return Some((2, first_of_next_month(today), None)),
                "year" | "anno" => {
                    return NaiveDate::from_ymd_opt(today.year() + 1, 1, 1).map(|d| (2, d, None));
                }
                _ => {}
            }
        }
        if n == "weekend" {
            return Some((2, next_weekday(today, 5, this), None));
        }
    }
    // "settimana prossima", "mese prossimo", "lunedì prossimo"
    if matches!(key(i + 1), "prossima" | "prossimo") {
        match k {
            "settimana" => return Some((2, next_weekday(today, 0, false), None)),
            "mese" => return Some((2, first_of_next_month(today), None)),
            "anno" => return NaiveDate::from_ymd_opt(today.year() + 1, 1, 1).map(|d| (2, d, None)),
            _ => {
                if let Some(wd) = weekday(k) {
                    return Some((2, next_weekday(today, wd, false), None));
                }
            }
        }
    }
    if let Some(wd) = weekday(k) {
        return Some((1, next_weekday(today, wd, true), None));
    }

    // in / tra / fra N units
    if matches!(k, "in" | "tra" | "fra") {
        let (count, unit_at) = match key(i + 1) {
            "un'ora" => (1, None),
            w => match number(w) {
                Some(n) => (n, Some(i + 2)),
                None => (0, None),
            },
        };
        let u = match unit_at {
            Some(j) => unit(key(j)),
            None if key(i + 1) == "un'ora" => Some(Unit::Minutes(60)),
            None => None,
        };
        if let Some(u) = u {
            let used = if unit_at.is_some() { 3 } else { 2 };
            return match u {
                Unit::Days(d) => Some((used, plus(count * d), None)),
                Unit::Months(m) => today
                    .checked_add_months(chrono::Months::new((count * m) as u32))
                    .map(|d| (used, d, None)),
                Unit::Minutes(m) => {
                    let at = c.now + Duration::minutes(count * m);
                    Some((used, at.date(), Some(at.time())))
                }
            };
        }
    }

    // 2026-12-25
    if let Some(d) = crate::dates::parse_date(k) {
        return Some((1, d, None));
    }
    // 25/12, 25/12/2026, 12/25, 25.12.
    let raw = toks.get(i).map(|t| t.raw.as_str()).unwrap_or("");
    let numeric_sep = if k.contains('/') {
        Some('/')
    } else if k.contains('.') && (raw.ends_with('.') || k.matches('.').count() == 2) {
        Some('.')
    } else {
        None
    };
    if let Some(sep) = numeric_sep {
        let parts: Vec<&str> = k.split(sep).filter(|p| !p.is_empty()).collect();
        if (2..=3).contains(&parts.len()) && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit())) {
            let a: u32 = parts[0].parse().ok()?;
            let b: u32 = parts[1].parse().ok()?;
            let year = parts.get(2).and_then(|y| y.parse::<i32>().ok()).map(|y| if y < 100 { 2000 + y } else { y });
            // Day first, unless the first number cannot be a month day pair.
            let (day, mon) = if b > 12 && a <= 12 { (b, a) } else { (a, b) };
            if let Some(d) = month_day(c, year, mon, day) {
                return Some((1, d, None));
            }
        }
    }

    // 25 dicembre [2027], dec 25 [2027]
    if let (Some(day), Some(mon)) = (day_number(k), month(key(i + 1))) {
        let year = year_number(key(i + 2));
        if let Some(d) = month_day(c, year, mon, day) {
            return Some((if year.is_some() { 3 } else { 2 }, d, None));
        }
    }
    if let (Some(mon), Some(day)) = (month(k), day_number(key(i + 1))) {
        let year = year_number(key(i + 2));
        if let Some(d) = month_day(c, year, mon, day) {
            return Some((if year.is_some() { 3 } else { 2 }, d, None));
        }
    }
    None
}

/// A month and day, in the given year or else the next time it comes round.
fn month_day(c: &Ctx, year: Option<i32>, mon: u32, day: u32) -> Option<NaiveDate> {
    match year {
        Some(y) => NaiveDate::from_ymd_opt(y, mon, day),
        None => {
            let d = NaiveDate::from_ymd_opt(c.today.year(), mon, day)?;
            if d < c.today {
                NaiveDate::from_ymd_opt(c.today.year() + 1, mon, day)
            } else {
                Some(d)
            }
        }
    }
}

/// A time phrase at `i`: (words used, time, said am/pm explicitly).
fn time_at(toks: &[Tok], i: usize) -> Option<(usize, NaiveTime, bool)> {
    let key = |j: usize| toks.get(j).map(|t| t.key.as_str()).unwrap_or("");
    let lead = match (key(i), key(i + 1)) {
        ("alle", "ore") => 2,
        ("at", _) | ("alle", _) | ("ore", _) | ("@", _) | ("by", _) | ("verso", _) | ("entro", _) => 1,
        ("a", "mezzogiorno") | ("a", "mezzanotte") => 1,
        _ => 0,
    };
    let j = i + lead;
    let k = key(j);
    match k {
        "noon" | "midday" | "mezzogiorno" => return Some((lead + 1, hm(12, 0), true)),
        "midnight" | "mezzanotte" => return Some((lead + 1, hm(0, 0), true)),
        _ => {}
    }
    if k.is_empty() {
        return None;
    }
    let ampm = |s: &str| matches!(s, "am" | "pm" | "a.m" | "p.m");
    let has_suffix = k.ends_with("am") || k.ends_with("pm");
    let has_colon = k.contains(':') && k.chars().next().is_some_and(|c| c.is_ascii_digit());
    // A bare number is a time only after "at"/"alle" or before "am"/"pm".
    if ampm(key(j + 1)) && k.chars().all(|c| c.is_ascii_digit()) {
        let t = clock_from(&format!("{k}{}", key(j + 1).replace('.', "")))?;
        return Some((lead + 2, t, true));
    }
    if lead == 0 && !has_suffix && !has_colon {
        return None;
    }
    if lead == 0 && has_colon && !k.chars().all(|c| c.is_ascii_digit() || c == ':' || c == 'a' || c == 'p' || c == 'm') {
        return None;
    }
    let t = clock_from(k)?;
    Some((lead + 1, t, has_suffix))
}

/// A repeat rule at `i`: (words used, unit, interval, weekday it fixes).
fn repeat_at(toks: &[Tok], i: usize) -> Option<(usize, &'static str, i64, Option<u32>)> {
    let key = |j: usize| toks.get(j).map(|t| t.key.as_str()).unwrap_or("");
    let k = key(i);
    match k {
        "daily" | "quotidianamente" => return Some((1, "daily", 1, None)),
        "weekly" | "settimanalmente" => return Some((1, "weekly", 1, None)),
        "monthly" | "mensilmente" => return Some((1, "monthly", 1, None)),
        "yearly" | "annually" | "annualmente" => return Some((1, "yearly", 1, None)),
        _ => {}
    }
    // tutti i giorni, tutte le settimane, tutti i mesi, tutti gli anni
    if matches!(k, "tutti" | "tutte") && matches!(key(i + 1), "i" | "le" | "gli") {
        if let Some(u) = crate::dates::repeat_unit(key(i + 2)).filter(|u| !u.is_empty()) {
            return Some((3, u, 1, None));
        }
        if let Some(wd) = weekday(key(i + 2).trim_end_matches('s')) {
            return Some((3, "weekly", 1, Some(wd)));
        }
    }
    if !matches!(k, "every" | "each" | "ogni") {
        return None;
    }
    let mut j = i + 1;
    let mut interval = 1;
    if key(j) == "other" {
        interval = 2;
        j += 1;
    } else if let Some(n) = number(key(j)).filter(|_| unit(key(j)).is_none()) {
        if !matches!(key(j), "a" | "an" | "un" | "una" | "uno") {
            interval = n;
            j += 1;
        }
    }
    if let Some(wd) = weekday(key(j)) {
        return Some((j - i + 1, "weekly", interval, Some(wd)));
    }
    let u = crate::dates::repeat_unit(key(j)).filter(|u| !u.is_empty())?;
    Some((j - i + 1, u, interval, None))
}

fn priority_of(raw: &str) -> Option<i64> {
    let body = raw.strip_prefix('!')?;
    if body.chars().all(|c| c == '!') {
        return Some((body.len() as i64 + 1).min(3));
    }
    Some(match fold(body).as_str() {
        "high" | "h" | "alta" | "urgent" | "urgente" | "3" => 3,
        "medium" | "med" | "m" | "media" | "2" => 2,
        "low" | "l" | "bassa" | "1" => 1,
        "none" | "0" | "nessuna" => 0,
        _ => return None,
    })
}

fn remind_at(toks: &[Tok], i: usize) -> Option<usize> {
    let key = |j: usize| toks.get(j).map(|t| t.key.as_str()).unwrap_or("");
    match (key(i), key(i + 1), key(i + 2)) {
        ("remind", "me", "to") | ("remind", "me", "about") => Some(3),
        ("remind", "me", _) => Some(2),
        ("ricordami", "di", _) | ("ricordarmi", "di", _) | ("ricordami", "che", _) => Some(2),
        ("ricordami", _, _) | ("ricordarmi", _, _) | ("reminder", _, _) | ("promemoria", _, _) => Some(1),
        _ => None,
    }
}

/// Words that may introduce a date ("on friday", "entro venerdì", "il 25").
const DATE_PREPS: &[&str] = &["on", "by", "due", "for", "per", "entro", "il", "lo", "la", "di", "da", "from", "before", "prima", "nel", "the"];

struct Walk {
    parsed: Parsed,
    /// A time a date phrase implied ("tonight" = 20:00).
    implied_time: Option<NaiveTime>,
    explicit_time: Option<(NaiveTime, bool)>,
    weekday_from_repeat: Option<u32>,
    kept: Vec<usize>,
}

fn walk(text: &str, now: NaiveDateTime) -> (Walk, Vec<Tok>) {
    let toks: Vec<Tok> = text
        .split_whitespace()
        .map(|w| Tok { raw: w.to_string(), key: fold(w) })
        .collect();
    let c = Ctx { today: now.date(), now };
    let mut w = Walk {
        parsed: Parsed::default(),
        implied_time: None,
        explicit_time: None,
        weekday_from_repeat: None,
        kept: Vec::new(),
    };
    let mut i = 0;
    while i < toks.len() {
        let raw = toks[i].raw.as_str();
        if raw.starts_with('!') {
            if let Some(p) = priority_of(raw.trim_end_matches([',', '.'])) {
                w.parsed.priority = Some(p);
                i += 1;
                continue;
            }
        }
        if let Some(name) = raw.strip_prefix('#') {
            let name = name.trim_end_matches([',', '.', ';']).replace('_', " ");
            if !name.trim().is_empty() {
                w.parsed.list = Some(name.trim().to_string());
                i += 1;
                continue;
            }
        }
        if let Some(n) = remind_at(&toks, i) {
            w.parsed.remind = true;
            i += n;
            continue;
        }
        if let Some((n, u, interval, wd)) = repeat_at(&toks, i) {
            w.parsed.repeat = Some((u, interval));
            if wd.is_some() {
                w.weekday_from_repeat = wd;
            }
            i += n;
            continue;
        }
        // A date, possibly after a preposition.
        let date_hit = date_at(&c, &toks, i).map(|hit| (0, hit)).or_else(|| {
            if DATE_PREPS.contains(&toks[i].key.as_str()) {
                date_at(&c, &toks, i + 1).map(|hit| (1, hit))
            } else {
                None
            }
        });
        if let Some((lead, (n, date, implied))) = date_hit {
            if w.parsed.due_date.is_none() {
                w.parsed.due_date = Some(date);
                if implied.is_some() {
                    w.implied_time = implied;
                }
                i += lead + n;
                if let Some((m, t)) = daypart_at(&toks, i) {
                    w.implied_time = Some(t);
                    i += m;
                }
                continue;
            }
        }
        if let Some((n, t, ampm)) = time_at(&toks, i) {
            if w.explicit_time.is_none() {
                w.explicit_time = Some((t, ampm));
                i += n;
                if let Some((m, part)) = daypart_at(&toks, i) {
                    // "alle 9 di sera" is 21:00, "at 8 in the morning" stays.
                    if !ampm && t.hour() < 12 && part.hour() >= 12 {
                        w.explicit_time = Some((hm(t.hour() + 12, t.minute()), true));
                    } else if w.implied_time.is_none() {
                        w.implied_time = Some(part);
                    }
                    i += m;
                }
                continue;
            }
        }
        w.kept.push(i);
        i += 1;
    }
    (w, toks)
}

/// Parse quick-add text against the local `now`.
pub fn parse_quick(text: &str, now: NaiveDateTime) -> Parsed {
    let (mut w, toks) = walk(text, now);
    let today = now.date();

    let time = match (w.explicit_time, w.implied_time) {
        (Some((t, ampm)), Some(implied)) if !ampm && t.hour() < 12 && implied.hour() >= 12 => {
            Some(hm(t.hour() + 12, t.minute()))
        }
        (Some((t, _)), _) => Some(t),
        (None, implied) => implied,
    };
    if let (Some(wd), None) = (w.weekday_from_repeat, w.parsed.due_date) {
        w.parsed.due_date = Some(next_weekday(today, wd, true));
    }
    if let (Some(t), None) = (time, w.parsed.due_date) {
        // A time alone is the next time the clock shows it.
        w.parsed.due_date = Some(if t > now.time() { today } else { today + Duration::days(1) });
    }
    if w.parsed.repeat.is_some() && w.parsed.due_date.is_none() {
        w.parsed.due_date = Some(today);
    }
    w.parsed.due_time = time;

    let title: Vec<&str> = w.kept.iter().map(|&i| toks[i].raw.as_str()).collect();
    let title = title.join(" ");
    let title = title.trim_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '-'));
    w.parsed.title = if title.is_empty() { text.trim().to_string() } else { title.to_string() };
    w.parsed
}

/// A date and/or time phrase and nothing else ("next friday 9am",
/// "domani sera"). `None` when any word is left over.
pub fn parse_when(text: &str, now: NaiveDateTime) -> Option<(Option<NaiveDate>, Option<NaiveTime>)> {
    let (w, _) = walk(text, now);
    if !w.kept.is_empty() {
        return None;
    }
    let p = parse_quick(text, now);
    if p.due_date.is_none() && p.due_time.is_none() {
        return None;
    }
    Some((p.due_date, p.due_time))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::{fmt_date, fmt_time};

    /// Saturday 5 December 2026, 10:00.
    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 5).unwrap().and_hms_opt(10, 0, 0).unwrap()
    }

    fn p(s: &str) -> Parsed {
        parse_quick(s, now())
    }

    fn date(p: &Parsed) -> String {
        p.due_date.map(fmt_date).unwrap_or_default()
    }

    fn time(p: &Parsed) -> String {
        p.due_time.map(fmt_time).unwrap_or_default()
    }

    #[test]
    fn the_example() {
        let r = p("buy milk tomorrow 9am !high #shopping");
        assert_eq!(r.title, "buy milk");
        assert_eq!(date(&r), "2026-12-06");
        assert_eq!(time(&r), "09:00");
        assert_eq!(r.priority, Some(3));
        assert_eq!(r.list.as_deref(), Some("shopping"));
    }

    #[test]
    fn italian_reminder() {
        let r = p("ricordami di comprare il latte domani alle 9");
        assert!(r.remind);
        assert_eq!(r.title, "comprare il latte");
        assert_eq!(date(&r), "2026-12-06");
        assert_eq!(time(&r), "09:00");

        let r = p("chiamare Marco stasera alle 9");
        assert_eq!(r.title, "chiamare Marco");
        assert_eq!(date(&r), "2026-12-05");
        assert_eq!(time(&r), "21:00");

        let r = p("dentista lunedì prossimo alle 15:30 !alta");
        assert_eq!(r.title, "dentista");
        assert_eq!(date(&r), "2026-12-07");
        assert_eq!(time(&r), "15:30");
        assert_eq!(r.priority, Some(3));

        let r = p("pagare affitto il 25 dicembre");
        assert_eq!(r.title, "pagare affitto");
        assert_eq!(date(&r), "2026-12-25");

        let r = p("riunione domani sera");
        assert_eq!(time(&r), "19:00");
        let r = p("palestra alle 7 di sera");
        assert_eq!(time(&r), "19:00");
        assert_eq!(date(&r), "2026-12-05");
    }

    #[test]
    fn dates_in_english() {
        assert_eq!(date(&p("x today")), "2026-12-05");
        assert_eq!(date(&p("x day after tomorrow")), "2026-12-07");
        assert_eq!(date(&p("x on friday")), "2026-12-11");
        assert_eq!(date(&p("x saturday")), "2026-12-05");
        assert_eq!(date(&p("x next saturday")), "2026-12-12");
        assert_eq!(date(&p("x next week")), "2026-12-07");
        assert_eq!(date(&p("x next month")), "2027-01-01");
        assert_eq!(date(&p("x in 3 days")), "2026-12-08");
        assert_eq!(date(&p("x in two weeks")), "2026-12-19");
        assert_eq!(date(&p("x dec 24")), "2026-12-24");
        assert_eq!(date(&p("x december 1st")), "2027-12-01");
        assert_eq!(date(&p("x 2027-03-04")), "2027-03-04");
        assert_eq!(date(&p("x 25/12")), "2026-12-25");
        assert_eq!(date(&p("x 12/25")), "2026-12-25");
        assert_eq!(date(&p("x 3/1/2027")), "2027-01-03");
        assert_eq!(date(&p("x end of month")), "2026-12-31");
        assert_eq!(date(&p("x tra 2 giorni")), "2026-12-07");
        assert_eq!(date(&p("x fine mese")), "2026-12-31");
    }

    #[test]
    fn times() {
        let r = p("call at 9");
        assert_eq!((r.title.as_str(), time(&r).as_str(), date(&r).as_str()), ("call", "09:00", "2026-12-06"));
        let r = p("call 14:30");
        assert_eq!((time(&r).as_str(), date(&r).as_str()), ("14:30", "2026-12-05"));
        assert_eq!(time(&p("lunch at noon")), "12:00");
        assert_eq!(time(&p("x 9 pm")), "21:00");
        assert_eq!(time(&p("x tonight at 8")), "20:00");
        let r = p("tea in 30 minutes");
        assert_eq!((time(&r).as_str(), date(&r).as_str()), ("10:30", "2026-12-05"));
        let r = p("tè tra un'ora");
        assert_eq!(time(&r), "11:00");
    }

    #[test]
    fn numbers_stay_in_the_title() {
        let r = p("buy 2 apples");
        assert_eq!(r.title, "buy 2 apples");
        assert!(r.due_date.is_none() && r.due_time.is_none());
        let r = p("read chapter 9 of the book");
        assert_eq!(r.title, "read chapter 9 of the book");
        assert!(r.due_date.is_none());
        let r = p("compra il pane");
        assert_eq!(r.title, "compra il pane");
    }

    #[test]
    fn priorities_and_lists() {
        assert_eq!(p("x !").priority, Some(1));
        assert_eq!(p("x !!").priority, Some(2));
        assert_eq!(p("x !!!").priority, Some(3));
        assert_eq!(p("x !media").priority, Some(2));
        assert_eq!(p("x !low").priority, Some(1));
        assert_eq!(p("x #grocery_list").list.as_deref(), Some("grocery list"));
        assert_eq!(p("Hello!").title, "Hello!");
    }

    #[test]
    fn repeats() {
        let r = p("water plants every 3 days");
        assert_eq!(r.title, "water plants");
        assert_eq!(r.repeat, Some(("daily", 3)));
        assert_eq!(date(&r), "2026-12-05");
        let r = p("standup every monday 9:30");
        assert_eq!(r.repeat, Some(("weekly", 1)));
        assert_eq!(date(&r), "2026-12-07");
        assert_eq!(time(&r), "09:30");
        assert_eq!(p("x ogni 2 settimane").repeat, Some(("weekly", 2)));
        assert_eq!(p("x tutti i giorni").repeat, Some(("daily", 1)));
        assert_eq!(p("x ogni mese").repeat, Some(("monthly", 1)));
        assert_eq!(p("x yearly").repeat, Some(("yearly", 1)));
        assert_eq!(p("x every other week").repeat, Some(("weekly", 2)));
        let r = p("x ogni venerdì");
        assert_eq!((r.repeat, date(&r)), (Some(("weekly", 1)), "2026-12-11".to_string()));
    }

    #[test]
    fn when_phrases() {
        let (d, t) = parse_when("next friday 9am", now()).unwrap();
        assert_eq!(d.map(fmt_date).as_deref(), Some("2026-12-11"));
        assert_eq!(t.map(fmt_time).as_deref(), Some("09:00"));
        assert!(parse_when("buy milk", now()).is_none());
        assert_eq!(parse_when("domani", now()).unwrap().0.map(fmt_date).as_deref(), Some("2026-12-06"));
    }

    #[test]
    fn empty_title_keeps_the_text() {
        assert_eq!(p("tomorrow").title, "tomorrow");
    }
}
