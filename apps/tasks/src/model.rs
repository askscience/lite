//! The window's pure helpers, after LiteAura's `model.js`: what each view shows,
//! date and repeat labels, and grouping. No drawing and no database.

use chrono::{Datelike, NaiveDate};
use lite_tasks_core::dates::parse_date;
use lite_tasks_core::store::{Task, INBOX};
use lite_ui::i18n;

/// What the middle pane shows.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum View {
    Today,
    Upcoming,
    Overdue,
    Completed,
    List(String),
    Search,
}

/// The smart views, in the rail's order.
pub const SMART: [View; 4] = [View::Today, View::Upcoming, View::Overdue, View::Completed];

impl View {
    /// The `view` of `store::Filter`.
    pub fn filter_view(&self) -> &'static str {
        match self {
            View::Today => "today",
            View::Upcoming => "upcoming",
            View::Overdue => "overdue",
            View::Completed => "completed",
            View::List(_) | View::Search => "",
        }
    }

    pub fn label_key(&self) -> &'static str {
        match self {
            View::Today => "plugin.tasks.view.today",
            View::Upcoming => "plugin.tasks.view.upcoming",
            View::Overdue => "plugin.tasks.view.overdue",
            View::Completed => "plugin.tasks.view.completed",
            View::List(_) => "plugin.tasks.view.inbox",
            View::Search => "plugin.tasks.search.placeholder",
        }
    }

    /// Whether the quick-add field shows.
    pub fn has_quick_add(&self) -> bool {
        !matches!(self, View::Completed | View::Search)
    }
}

/// Colours a list can carry (LiteAura's `--tasks-c-*`): user data, not theme.
pub const LIST_COLORS: [(&str, u32); 9] = [
    ("red", 0xe5484d),
    ("orange", 0xf76b15),
    ("yellow", 0xe2a336),
    ("green", 0x30a46c),
    ("teal", 0x12a594),
    ("blue", 0x3e63dd),
    ("purple", 0x8e4ec6),
    ("pink", 0xd6409f),
    ("gray", 0x8b8d98),
];

/// The RGB of a list colour name.
pub fn list_rgb(name: &str) -> Option<u32> {
    LIST_COLORS.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

/// Icons offered for a list, with their label keys.
pub const LIST_ICONS: [(&str, &str); 8] = [
    ("ui/list", "plugin.tasks.icon.list"),
    ("ui/star", "plugin.tasks.icon.star"),
    ("ui/home", "plugin.tasks.icon.home"),
    ("ui/user", "plugin.tasks.icon.user"),
    ("ui/mail", "plugin.tasks.icon.mail"),
    ("ui/music", "plugin.tasks.icon.music"),
    ("ui/car", "plugin.tasks.icon.car"),
    ("ui/brain", "plugin.tasks.icon.brain"),
];

pub const REPEAT_UNITS: [&str; 4] = ["daily", "weekly", "monthly", "yearly"];

/// The name a list shows: the Inbox in the interface language.
pub fn list_name(id: &str, name: &str) -> String {
    if id == INBOX {
        i18n::t("plugin.tasks.view.inbox").to_string()
    } else {
        name.to_string()
    }
}

fn nth(key: &'static str, i: usize) -> &'static str {
    i18n::t(key).split(',').nth(i).unwrap_or("")
}

/// The short weekday name, 0 = Monday.
pub fn weekday_name(i: usize) -> &'static str {
    nth("plugin.tasks.date.weekdays", i)
}

/// The short month name, 0 = January.
pub fn month_name(i: usize) -> &'static str {
    nth("plugin.tasks.date.months", i)
}

/// Today / Tomorrow / Yesterday, the weekday in the coming week, else the date
/// (with the year when it differs).
pub fn date_label(d: NaiveDate, today: NaiveDate) -> String {
    if let 2..=6 = (d - today).num_days() {
        return weekday_name(d.weekday().num_days_from_monday() as usize).to_string();
    }
    field_label(d, today)
}

/// The label of a date in a date field: Today / Tomorrow / Yesterday, else the
/// weekday, day and month (and the year when it differs), never a bare weekday.
pub fn field_label(d: NaiveDate, today: NaiveDate) -> String {
    match (d - today).num_days() {
        0 => return i18n::t("plugin.tasks.date.today").to_string(),
        1 => return i18n::t("plugin.tasks.date.tomorrow").to_string(),
        -1 => return i18n::t("plugin.tasks.date.yesterday").to_string(),
        _ => {}
    }
    let day = d.day().to_string();
    let s = i18n::tf(
        "plugin.tasks.date.date",
        &[("weekday", weekday_name(d.weekday().num_days_from_monday() as usize)), ("day", &day), ("month", month_name(d.month0() as usize))],
    );
    if d.year() != today.year() {
        format!("{s} {}", d.year())
    } else {
        s
    }
}

/// The label of an ISO date ("" when it is not one).
pub fn iso_label(iso: &str, today: NaiveDate) -> String {
    parse_date(iso).map(|d| date_label(d, today)).unwrap_or_default()
}

/// How the due part of a row is colored.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DueTone {
    Plain,
    Today,
    Overdue,
}

/// The due part of a row: "Tomorrow 10:00" and its tone.
pub fn due_info(task: &Task, today: NaiveDate, overdue: bool) -> (String, DueTone) {
    if task.due_date.is_empty() {
        return (String::new(), DueTone::Plain);
    }
    let label = iso_label(&task.due_date, today);
    let text = if task.due_time.is_empty() { label } else { format!("{label} {}", task.due_time) };
    let tone = if task.is_done() {
        DueTone::Plain
    } else if overdue {
        DueTone::Overdue
    } else if parse_date(&task.due_date) == Some(today) {
        DueTone::Today
    } else {
        DueTone::Plain
    };
    (text, tone)
}

/// "Weekly", or "Every 2 weeks".
pub fn repeat_label(unit: &str, interval: i64) -> String {
    let (one, many) = match unit {
        "daily" => ("plugin.tasks.repeat.daily", "plugin.tasks.repeat.everyDays"),
        "weekly" => ("plugin.tasks.repeat.weekly", "plugin.tasks.repeat.everyWeeks"),
        "monthly" => ("plugin.tasks.repeat.monthly", "plugin.tasks.repeat.everyMonths"),
        "yearly" => ("plugin.tasks.repeat.yearly", "plugin.tasks.repeat.everyYears"),
        _ => return String::new(),
    };
    if interval <= 1 {
        i18n::t(one).to_string()
    } else {
        i18n::tf(many, &[("n", &interval.to_string())])
    }
}

pub fn priority_label(p: i64) -> &'static str {
    i18n::t(match p {
        1 => "plugin.tasks.priority.low",
        2 => "plugin.tasks.priority.medium",
        3 => "plugin.tasks.priority.high",
        _ => "plugin.tasks.priority.none",
    })
}

/// A section of the middle pane: a heading (empty for none) and its tasks, as
/// indexes into the loaded tasks.
#[derive(Debug, PartialEq)]
pub struct Group {
    pub label: String,
    pub overdue: bool,
    pub tasks: Vec<usize>,
}

/// Sections for a view: the date views group by due date (overdue first in
/// Today), Completed by the day of completion, a list (and a search) keeps its
/// order with the completed tasks after the open ones.
pub fn group_tasks(tasks: &[Task], view: &View, today: NaiveDate) -> Vec<Group> {
    if matches!(view, View::List(_) | View::Search) {
        let open: Vec<usize> = (0..tasks.len()).filter(|&i| !tasks[i].is_done()).collect();
        let done: Vec<usize> = (0..tasks.len()).filter(|&i| tasks[i].is_done()).collect();
        let mut out = Vec::new();
        if !open.is_empty() {
            out.push(Group { label: String::new(), overdue: false, tasks: open });
        }
        if !done.is_empty() {
            out.push(Group { label: i18n::t("plugin.tasks.view.completed").to_string(), overdue: false, tasks: done });
        }
        return out;
    }
    let today_iso = today.format("%Y-%m-%d").to_string();
    let mut out: Vec<(String, Group)> = Vec::new();
    for (i, task) in tasks.iter().enumerate() {
        let (key, label, overdue) = if *view == View::Completed {
            let day = task.completed_at.get(..10).unwrap_or("").to_string();
            let label = iso_label(&day, today);
            (day, label, false)
        } else if *view == View::Today && task.due_date < today_iso {
            ("overdue".to_string(), i18n::t("plugin.tasks.view.overdue").to_string(), true)
        } else if task.due_date.is_empty() {
            ("none".to_string(), i18n::t("plugin.tasks.date.noDate").to_string(), false)
        } else {
            (task.due_date.clone(), iso_label(&task.due_date, today), false)
        };
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some((_, g)) => g.tasks.push(i),
            None => out.push((key, Group { label, overdue, tasks: vec![i] })),
        }
    }
    out.into_iter().map(|(_, g)| g).collect()
}

/// `ids` with `id` moved one step up (-1) or down (+1).
pub fn step_id(ids: &[String], id: &str, delta: i32) -> Vec<String> {
    let mut out = ids.to_vec();
    if let Some(at) = ids.iter().position(|x| x == id) {
        let to = at as i64 + delta as i64;
        if to >= 0 && (to as usize) < ids.len() {
            let v = out.remove(at);
            out.insert(to as usize, v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() {
        i18n::load("lite-tasks-test", include_str!("../i18n/en.json"));
    }

    fn d(s: &str) -> NaiveDate {
        parse_date(s).unwrap()
    }

    fn task(id: &str, due: &str, done: &str) -> Task {
        Task {
            id: id.into(),
            list_id: INBOX.into(),
            title: id.into(),
            notes: String::new(),
            due_date: due.into(),
            due_time: String::new(),
            priority: 0,
            repeat_unit: String::new(),
            repeat_interval: 1,
            remind_at: String::new(),
            completed_at: done.into(),
            position: 0,
            created_at: String::new(),
            updated_at: String::new(),
            list_name: "Inbox".into(),
            list_color: String::new(),
            spawned_id: String::new(),
            subtasks: Vec::new(),
        }
    }

    #[test]
    fn labels() {
        setup();
        // Sunday 20 December 2026.
        let today = d("2026-12-20");
        assert_eq!(date_label(today, today), "Today");
        assert_eq!(date_label(d("2026-12-21"), today), "Tomorrow");
        assert_eq!(date_label(d("2026-12-19"), today), "Yesterday");
        assert_eq!(date_label(d("2026-12-23"), today), "Wed");
        assert_eq!(date_label(d("2026-12-31"), today), "Thu Dec 31");
        assert_eq!(date_label(d("2027-01-15"), today), "Fri Jan 15 2027");
        assert_eq!(repeat_label("weekly", 1), "Weekly");
        assert_eq!(repeat_label("weekly", 2), "Every 2 weeks");
        assert_eq!(repeat_label("", 1), "");
    }

    #[test]
    fn groups() {
        setup();
        let today = d("2026-12-20");
        let tasks = vec![task("a", "2026-12-18", ""), task("b", "2026-12-20", ""), task("c", "2026-12-20", "")];
        let g = group_tasks(&tasks, &View::Today, today);
        assert_eq!(g.len(), 2);
        assert!(g[0].overdue);
        assert_eq!(g[1].tasks, vec![1, 2]);
        let tasks = vec![task("a", "", "2026-12-20T10:00:00"), task("b", "", "")];
        let g = group_tasks(&tasks, &View::List(INBOX.into()), today);
        assert_eq!(g[0].tasks, vec![1]);
        assert_eq!(g[1].label, "Completed");
    }

    #[test]
    fn steps() {
        let ids: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(step_id(&ids, "b", -1), vec!["b", "a", "c"]);
        assert_eq!(step_id(&ids, "c", 1), ids);
    }
}
