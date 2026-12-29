//! Short requests that change the thread: "only the photos", "without mail", "what did
//! I do on Thursday?". The words come from the translations, so each language has its
//! own; what is not understood here may go to the assistant.

use crate::words::{matches, plain, split};
use crate::{Moment, When};
use chrono::{Datelike, Duration, NaiveDate};

/// The words of one language, each list separated by commas in the translations.
#[derive(Clone, Debug, Default)]
pub struct Words {
    pub only: Vec<String>,
    pub without: Vec<String>,
    pub add: Vec<String>,
    pub back: Vec<String>,
    pub show: Vec<String>,
    pub next: Vec<String>,
    pub yesterday: Vec<String>,
    pub today: Vec<String>,
    /// Monday first.
    pub days: Vec<String>,
    /// Each app's short name and the words for it.
    pub apps: Vec<(String, Vec<String>)>,
    /// How a question begins.
    pub question: Vec<String>,
    /// Articles and the like, skipped.
    pub small: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    App(String),
    /// What is still to come.
    Next,
    Words(Vec<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Only(What),
    Without(What),
    Add(What),
    Day(NaiveDate),
    Back,
}

/// A list as the translations write it.
pub fn list(s: &str) -> Vec<String> {
    s.split(',').map(|w| plain(w.trim())).filter(|w| !w.is_empty()).collect()
}

fn starts<'a>(text: &'a str, words: &[String]) -> Option<&'a str> {
    words.iter().filter_map(|w| text.strip_prefix(w.as_str())).filter(|r| r.is_empty() || r.starts_with(|c: char| !c.is_alphanumeric())).min_by_key(|r| r.len())
}

/// Whether `text` asks something, rather than naming what to look for.
pub fn question(text: &str, w: &Words) -> bool {
    let t = plain(text.trim());
    t.len() > 1 && t.ends_with(['?', '？', ';']) || starts(&t, &w.question).is_some_and(|rest| rest.trim().chars().count() > 1)
}

/// Where a phrase of one or more words stands among `words`.
fn phrase(words: &[String], p: &str) -> Option<usize> {
    let p: Vec<&str> = p.split(' ').collect();
    words.windows(p.len()).position(|w| w.iter().zip(&p).all(|(a, b)| a == b))
}

/// The request in `text`; `None` when it is a plain search. `subject`: a subject is on
/// the thread, so "add" and "back" mean something.
pub fn read(text: &str, w: &Words, today: NaiveDate, subject: bool) -> Option<Request> {
    let t = plain(text.trim());
    let day = |rest: &str| {
        let ws = split(rest);
        let has = |l: &[String]| l.iter().any(|x| ws.contains(x));
        if has(&w.yesterday) {
            return Some(today - Duration::days(1));
        }
        if has(&w.today) {
            return Some(today);
        }
        let i = w.days.iter().position(|x| ws.contains(x))?;
        let back = (i64::from(today.weekday().num_days_from_monday()) - i as i64).rem_euclid(7);
        Some(today - Duration::days(if back == 0 { 7 } else { back }))
    };
    let what = |rest: &str| {
        let ws: Vec<String> = split(rest).into_iter().filter(|x| !w.small.contains(x)).collect();
        if ws.is_empty() {
            return None;
        }
        if let Some((app, _)) = w.apps.iter().find(|(_, names)| ws.iter().any(|x| names.contains(x))) {
            return Some(What::App(app.clone()));
        }
        if w.next.iter().any(|p| phrase(&ws, p).is_some()) {
            return Some(What::Next);
        }
        Some(What::Words(ws))
    };
    if let Some(rest) = starts(&t, &w.show) {
        return day(rest).map(Request::Day);
    }
    if let Some(rest) = starts(&t, &w.only) {
        return day(rest).map(Request::Day).or_else(|| what(rest).map(Request::Only));
    }
    if let Some(rest) = starts(&t, &w.without) {
        return what(rest).map(Request::Without);
    }
    if subject {
        if let Some(rest) = starts(&t, &w.add) {
            return what(rest).map(Request::Add);
        }
        if starts(&t, &w.back).is_some() {
            return Some(Request::Back);
        }
    }
    // "What is left to do": nothing but words for what comes.
    let ws = split(&t);
    if ws.len() > 1 {
        let mut rest = ws.clone();
        let mut found = false;
        for p in &w.next {
            while let Some(i) = phrase(&rest, p) {
                rest.drain(i..i + p.split(' ').count());
                found = true;
            }
        }
        if found && rest.iter().all(|x| w.small.contains(x)) {
            return Some(Request::Only(What::Next));
        }
    }
    // The name of a day alone is that day.
    if ws.len() == 1 { day(&t).map(Request::Day) } else { None }
}

impl What {
    pub fn holds(&self, m: &Moment) -> bool {
        match self {
            What::App(a) => m.app == *a,
            What::Next => m.when != When::Past,
            What::Words(ws) => matches(ws, &format!("{} {} {} {}", m.title, m.sub, m.place, m.words)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn english() -> Words {
        Words {
            only: list("only,just"),
            without: list("without,remove,hide"),
            add: list("add,put"),
            back: list("back"),
            show: list("what did i do,show me"),
            next: list("missing,left,next,to do"),
            yesterday: list("yesterday"),
            today: list("today"),
            days: list("monday,tuesday,wednesday,thursday,friday,saturday,sunday"),
            apps: vec![("photos".into(), list("photos,pictures")), ("chat".into(), list("chat"))],
            small: list("the,what,is"),
            question: list("what,how,can you"),
        }
    }

    #[test]
    fn requests_and_plain_searches() {
        let (w, tue) = (english(), NaiveDate::from_ymd_opt(2026, 12, 29).unwrap());
        let r = |s: &str| read(s, &w, tue, true);
        assert_eq!(r("Only the photos"), Some(Request::Only(What::App("photos".into()))));
        assert_eq!(r("without the chat"), Some(Request::Without(What::App("chat".into()))));
        assert_eq!(r("only what is left"), Some(Request::Only(What::Next)));
        assert_eq!(r("Add the travel costs"), Some(Request::Add(What::Words(vec!["travel".into(), "costs".into()]))));
        assert_eq!(r("What did I do on Thursday?"), Some(Request::Day(NaiveDate::from_ymd_opt(2026, 12, 24).unwrap())));
        assert_eq!(r("tuesday"), Some(Request::Day(NaiveDate::from_ymd_opt(2026, 12, 22).unwrap())));
        assert_eq!(r("yesterday"), Some(Request::Day(NaiveDate::from_ymd_opt(2026, 12, 28).unwrap())));
        assert_eq!(r("back"), Some(Request::Back));
        assert_eq!(r("What is left to do?"), Some(Request::Only(What::Next)));
        assert_eq!(r("only to do"), Some(Request::Only(What::Next)));
        assert_eq!(r("next"), None);
        assert_eq!(r("next train"), None);
        assert_eq!(r("lisbon"), None);
        assert_eq!(r("addresses"), None);
        assert_eq!(r("only"), None);
        assert_eq!(read("add the photos", &w, tue, false), None);
    }
}
