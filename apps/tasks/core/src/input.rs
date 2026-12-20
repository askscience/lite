//! One reading of task fields for the window's routes and the assistant's
//! tools alike: a JSON object in, a [`TaskInput`] out.
//!
//! Absent keys mean "leave as is"; an empty string clears a field. The
//! spellings models tend to use are accepted (`due`/`date`/`when`,
//! `time`, `description` for notes, priority as a word or a number, the
//! repeat rule as a word or an object, `list` as a name or an id).

use chrono::NaiveDateTime;
use serde_json::Value;

use lite_compat::db::Db;
use lite_compat::errors::AppError;

use crate::dates::{fmt_date, fmt_moment, fmt_time, normalize_time, parse_date, parse_moment, repeat_unit};
use crate::parse::{parse_quick, parse_when};
use crate::store;

#[derive(Debug, Clone, PartialEq)]
pub enum Remind {
    Off,
    /// At the due time (09:00 on the due day when it has no time).
    AtDue,
    /// At a moment, "YYYY-MM-DDTHH:MM".
    At(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubtaskIn {
    pub id: Option<String>,
    pub title: String,
    pub done: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TaskInput {
    pub title: Option<String>,
    pub notes: Option<String>,
    pub due_date: Option<String>,
    pub due_time: Option<String>,
    pub priority: Option<i64>,
    /// ("", _) clears the rule.
    pub repeat: Option<(String, i64)>,
    pub remind: Option<Remind>,
    pub list_id: Option<String>,
    pub subtasks: Option<Vec<SubtaskIn>>,
}

fn str_of(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| match v.get(*k) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Null) => Some(String::new()),
        _ => None,
    })
}

/// "high"/"alta"/3 → 3 … "none"/0 → 0.
pub fn priority_from(v: &Value) -> Result<Option<i64>, AppError> {
    let Some(p) = v.get("priority") else { return Ok(None) };
    let n = match p {
        Value::Number(n) => n.as_i64().unwrap_or(0),
        Value::String(s) => match s.trim().to_lowercase().as_str() {
            "" | "none" | "no" | "0" | "nessuna" => 0,
            "low" | "bassa" | "1" => 1,
            "medium" | "normal" | "media" | "normale" | "2" => 2,
            "high" | "urgent" | "alta" | "urgente" | "important" | "3" => 3,
            other => return Err(AppError::BadRequest(format!("unknown priority \"{other}\": use none, low, medium or high"))),
        },
        Value::Bool(true) => 3,
        Value::Null | Value::Bool(false) => 0,
        _ => return Err(AppError::BadRequest("priority must be none, low, medium or high".into())),
    };
    Ok(Some(n.clamp(0, 3)))
}

/// A date the user or model wrote: ISO, an ISO date-time, or words
/// ("tomorrow", "venerdì prossimo"). Returns (date, time if it carried one).
pub fn when_from(s: &str, now: NaiveDateTime) -> Result<(String, Option<String>), AppError> {
    let t = s.trim();
    if t.is_empty() {
        return Ok((String::new(), None));
    }
    if let Some(d) = parse_date(t) {
        return Ok((fmt_date(d), None));
    }
    if let Some(m) = parse_moment(t) {
        return Ok((fmt_date(m.date()), Some(fmt_time(m.time()))));
    }
    if t.len() >= 10 {
        if let Some(d) = parse_date(&t[..10]) {
            return Ok((fmt_date(d), None));
        }
    }
    match parse_when(t, now) {
        Some((Some(d), time)) => Ok((fmt_date(d), time.map(fmt_time))),
        Some((None, Some(time))) => Ok((fmt_date(now.date()), Some(fmt_time(time)))),
        _ => Err(AppError::BadRequest(format!(
            "invalid date \"{s}\": use YYYY-MM-DD or words like \"tomorrow\" or \"next friday\""
        ))),
    }
}

fn repeat_from(v: &Value) -> Result<Option<(String, i64)>, AppError> {
    let interval_key = ["repeat_interval", "interval", "every"]
        .iter()
        .find_map(|k| v.get(*k).and_then(|x| x.as_i64()));
    let rule = match v.get("repeat").or_else(|| v.get("recurrence")).or_else(|| v.get("repeat_unit")) {
        None => {
            return Ok(None);
        }
        Some(Value::Null) | Some(Value::Bool(false)) => Some((String::new(), 1)),
        Some(Value::String(s)) => {
            let u = repeat_unit(s).ok_or_else(|| {
                AppError::BadRequest(format!("unknown repeat \"{s}\": use daily, weekly, monthly, yearly or none"))
            })?;
            Some((u.to_string(), interval_key.unwrap_or(1)))
        }
        Some(Value::Object(o)) => {
            let unit = o.get("unit").and_then(|u| u.as_str()).unwrap_or("");
            let u = repeat_unit(unit).ok_or_else(|| {
                AppError::BadRequest(format!("unknown repeat unit \"{unit}\": use daily, weekly, monthly or yearly"))
            })?;
            let n = o.get("interval").and_then(|n| n.as_i64()).or(interval_key).unwrap_or(1);
            Some((u.to_string(), n))
        }
        Some(_) => return Err(AppError::BadRequest("repeat must be a word or {unit, interval}".into())),
    };
    Ok(rule.map(|(u, n)| (u, n.clamp(1, 999))))
}

fn remind_from(v: &Value, now: NaiveDateTime) -> Result<Option<Remind>, AppError> {
    if let Some(r) = v.get("remind") {
        match r {
            Value::Bool(true) => return Ok(Some(Remind::AtDue)),
            Value::Bool(false) | Value::Null => return Ok(Some(Remind::Off)),
            Value::String(s) if s.trim().is_empty() => return Ok(Some(Remind::Off)),
            Value::String(s) => return moment_from(s, now).map(|m| Some(Remind::At(m))),
            _ => {}
        }
    }
    if let Some(s) = str_of(v, &["remind_at", "reminder", "remind_time"]) {
        if s.trim().is_empty() {
            return Ok(Some(Remind::Off));
        }
        if s.trim().eq_ignore_ascii_case("due") {
            return Ok(Some(Remind::AtDue));
        }
        return moment_from(&s, now).map(|m| Some(Remind::At(m)));
    }
    Ok(None)
}

/// A reminder moment: ISO date-time or words ("tomorrow 9am", "in 2 hours").
fn moment_from(s: &str, now: NaiveDateTime) -> Result<String, AppError> {
    if let Some(m) = parse_moment(s) {
        return Ok(fmt_moment(m));
    }
    match parse_when(s.trim(), now) {
        Some((d, t)) => {
            let date = d.unwrap_or(now.date());
            let time = t.unwrap_or_else(|| chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap_or_default());
            Ok(fmt_moment(date.and_time(time)))
        }
        None => Err(AppError::BadRequest(format!(
            "invalid reminder \"{s}\": use YYYY-MM-DDTHH:MM or words like \"tomorrow 9am\""
        ))),
    }
}

fn subtasks_from(v: &Value) -> Result<Option<Vec<SubtaskIn>>, AppError> {
    let Some(raw) = v.get("subtasks").or_else(|| v.get("checklist")) else { return Ok(None) };
    let items = match raw {
        Value::Array(a) => a,
        Value::Null => return Ok(Some(Vec::new())),
        _ => return Err(AppError::BadRequest("subtasks must be a list".into())),
    };
    let mut out = Vec::new();
    for item in items {
        match item {
            Value::String(s) if !s.trim().is_empty() => out.push(SubtaskIn {
                id: None,
                title: s.trim().chars().take(300).collect(),
                done: false,
            }),
            Value::Object(o) => {
                let title = o.get("title").and_then(|t| t.as_str()).unwrap_or("").trim().to_string();
                if title.is_empty() {
                    continue;
                }
                out.push(SubtaskIn {
                    id: o.get("subtask_id").or_else(|| o.get("id")).and_then(|i| i.as_str()).map(str::to_string),
                    title: title.chars().take(300).collect(),
                    done: o.get("done").or_else(|| o.get("completed")).and_then(|d| d.as_bool()).unwrap_or(false),
                });
            }
            _ => {}
        }
    }
    Ok(Some(out))
}

impl TaskInput {
    /// Read task fields from `v`. `quick` (or `text`) is parsed first, so
    /// explicit fields win over what the parser found. A list named by
    /// `#name` or `list` that does not exist yet is created.
    pub fn from_json(v: &Value, db: &Db, uid: &str, now: NaiveDateTime) -> Result<Self, AppError> {
        let mut input = TaskInput::default();
        let mut quick_list = None;
        if let Some(q) = str_of(v, &["quick", "text"]).filter(|s| !s.trim().is_empty()) {
            let p = parse_quick(&q, now);
            input.title = Some(p.title.clone());
            if let Some(d) = p.due_date {
                input.due_date = Some(fmt_date(d));
            }
            if let Some(t) = p.due_time {
                input.due_time = Some(fmt_time(t));
            }
            input.priority = p.priority;
            input.repeat = p.repeat.map(|(u, n)| (u.to_string(), n));
            if p.remind {
                input.remind = Some(Remind::AtDue);
            }
            quick_list = p.list;
        }

        if let Some(t) = str_of(v, &["title", "name", "task"]) {
            let t = t.trim();
            if t.is_empty() {
                return Err(AppError::BadRequest("title cannot be empty".into()));
            }
            input.title = Some(t.chars().take(300).collect());
        }
        if let Some(n) = str_of(v, &["notes", "note", "description", "details"]) {
            input.notes = Some(n.trim().chars().take(10_000).collect());
        }
        if let Some(d) = str_of(v, &["due_date", "due", "date", "when", "day"]) {
            let (date, time) = when_from(&d, now)?;
            input.due_date = Some(date);
            if let Some(t) = time {
                input.due_time = Some(t);
            }
        }
        if let Some(t) = str_of(v, &["due_time", "time"]) {
            input.due_time = Some(normalize_time(&t).map_err(AppError::BadRequest)?);
        }
        if let Some(p) = priority_from(v)? {
            input.priority = Some(p);
        }
        if let Some(r) = repeat_from(v)? {
            input.repeat = Some(r);
        }
        if let Some(r) = remind_from(v, now)? {
            input.remind = Some(r);
        }
        if let Some(s) = subtasks_from(v)? {
            input.subtasks = Some(s);
        }
        let list = str_of(v, &["list_id", "list", "list_name", "project"]).or(quick_list);
        if let Some(l) = list {
            let l = l.trim();
            input.list_id = Some(if l.is_empty() {
                store::INBOX.to_string()
            } else {
                match store::resolve_list(db, uid, l)? {
                    Some(id) => id,
                    None => store::create_list(db, uid, l, "", "")?.id,
                }
            });
        }
        Ok(input)
    }
}
