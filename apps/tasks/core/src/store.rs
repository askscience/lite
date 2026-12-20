//! Tasks storage: lists, tasks, subtasks and reminders over the plugin's
//! synchronous SQLite handle. Routes and tools both call these functions,
//! so the window and the assistant always see the same behaviour.

use std::collections::HashMap;

use chrono::{Duration, NaiveDateTime};
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};

use crate::dates::{fmt_date, fmt_moment, next_due, parse_date, parse_moment};
use crate::input::{Remind, SubtaskIn, TaskInput};

/// The built-in list every task without a list belongs to.
pub const INBOX: &str = "inbox";

/// Colours a list may carry (names the window maps to theme tokens).
pub const LIST_COLORS: &[&str] = &["", "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink", "gray"];

/// Reminders more than this late (the machine was off) are not shown.
const STALE_REMINDER_HOURS: i64 = 24;

fn t(s: &str) -> Value {
    Value::text(s)
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/* ── Lists ─────────────────────────────────────────────────────── */

#[derive(Debug, Clone)]
pub struct TaskList {
    pub id: String,
    pub name: String,
    pub color: String,
    pub icon: String,
    pub position: i64,
}

impl TaskList {
    pub fn to_json(&self, open: i64) -> Json {
        json!({
            "list_id": self.id,
            "name": self.name,
            "color": self.color,
            "icon": self.icon,
            "position": self.position,
            "builtin": self.id == INBOX,
            "open_count": open,
        })
    }
}

fn inbox() -> TaskList {
    TaskList { id: INBOX.into(), name: "Inbox".into(), color: String::new(), icon: "ui/archive".into(), position: -1 }
}

pub fn lists(db: &Db, uid: &str) -> Result<Vec<TaskList>, AppError> {
    let rows = db.query(
        "SELECT id, name, color, icon, position FROM tasks_lists WHERE user_id = ?1 ORDER BY position, created_at",
        &[t(uid)],
    )?;
    let mut out = vec![inbox()];
    out.extend(rows.iter().map(|r| TaskList {
        id: as_text(&r[0]),
        name: as_text(&r[1]),
        color: as_text(&r[2]),
        icon: as_text(&r[3]),
        position: as_int(&r[4]),
    }));
    Ok(out)
}

pub fn get_list(db: &Db, uid: &str, id: &str) -> Result<Option<TaskList>, AppError> {
    Ok(lists(db, uid)?.into_iter().find(|l| l.id == id))
}

/// A list id from an id or a name (case-insensitive). "Inbox" and its
/// Italian name resolve to the built-in list.
pub fn resolve_list(db: &Db, uid: &str, id_or_name: &str) -> Result<Option<String>, AppError> {
    let v = id_or_name.trim().trim_start_matches('#');
    if v.is_empty() {
        return Ok(None);
    }
    let lower = v.to_lowercase();
    if matches!(lower.as_str(), "inbox" | "in arrivo" | "posta in arrivo" | "entrata") {
        return Ok(Some(INBOX.into()));
    }
    let all = lists(db, uid)?;
    if let Some(l) = all.iter().find(|l| l.id == v) {
        return Ok(Some(l.id.clone()));
    }
    Ok(all.iter().find(|l| l.id != INBOX && l.name.to_lowercase() == lower).map(|l| l.id.clone()))
}

fn clean_color(c: &str) -> Result<String, AppError> {
    let c = c.trim().to_lowercase();
    if LIST_COLORS.contains(&c.as_str()) {
        Ok(c)
    } else {
        Err(AppError::BadRequest(format!("unknown colour \"{c}\": use one of {}", LIST_COLORS[1..].join(", "))))
    }
}

fn clean_icon(i: &str) -> Result<String, AppError> {
    let i = i.trim();
    if i.is_empty() {
        return Ok(String::new());
    }
    let ok = i.starts_with("ui/")
        && i.len() < 40
        && i[3..].chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(i.to_string())
    } else {
        Err(AppError::BadRequest(format!("invalid icon \"{i}\": use a catalogue name like ui/star")))
    }
}

fn clean_list_name(db: &Db, uid: &str, name: &str, except: Option<&str>) -> Result<String, AppError> {
    let name: String = name.trim().trim_start_matches('#').trim().chars().take(60).collect();
    if name.is_empty() {
        return Err(AppError::BadRequest("list name required".into()));
    }
    let lower = name.to_lowercase();
    if lower == "inbox" {
        return Err(AppError::BadRequest("\"Inbox\" is the built-in list".into()));
    }
    let taken = lists(db, uid)?
        .iter()
        .any(|l| l.id != INBOX && Some(l.id.as_str()) != except && l.name.to_lowercase() == lower);
    if taken {
        return Err(AppError::BadRequest(format!("a list named \"{name}\" already exists")));
    }
    Ok(name)
}

pub fn create_list(db: &Db, uid: &str, name: &str, color: &str, icon: &str) -> Result<TaskList, AppError> {
    let name = clean_list_name(db, uid, name, None)?;
    let color = clean_color(color)?;
    let icon = clean_icon(icon)?;
    let pos = db.query("SELECT COALESCE(MAX(position), -1) + 1 FROM tasks_lists WHERE user_id = ?1", &[t(uid)])?;
    let position = pos.first().map(|r| as_int(&r[0])).unwrap_or(0);
    let id = new_id();
    db.execute(
        "INSERT INTO tasks_lists (id, user_id, name, color, icon, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        &[t(&id), t(uid), t(&name), t(&color), t(&icon), Value::Int(position)],
    )?;
    Ok(TaskList { id, name, color, icon, position })
}

pub fn update_list(
    db: &Db,
    uid: &str,
    id: &str,
    name: Option<&str>,
    color: Option<&str>,
    icon: Option<&str>,
) -> Result<TaskList, AppError> {
    if id == INBOX {
        return Err(AppError::BadRequest("the Inbox cannot be changed".into()));
    }
    let mut cur = get_list(db, uid, id)?.ok_or_else(|| AppError::NotFound("List not found".into()))?;
    let old_name = cur.name.clone();
    if let Some(n) = name {
        cur.name = clean_list_name(db, uid, n, Some(id))?;
    }
    if let Some(c) = color {
        cur.color = clean_color(c)?;
    }
    if let Some(i) = icon {
        cur.icon = clean_icon(i)?;
    }
    db.execute(
        "UPDATE tasks_lists SET name = ?1, color = ?2, icon = ?3, updated_at = datetime('now') WHERE id = ?4 AND user_id = ?5",
        &[t(&cur.name), t(&cur.color), t(&cur.icon), t(id), t(uid)],
    )?;
    if cur.name != old_name {
        // The list name is in each task's search subtitle.
        crate::search::refresh(db, uid, &task_ids_in_list(db, uid, id)?);
    }
    Ok(cur)
}

/// Delete a list. Its tasks move to the Inbox, or are deleted with it when
/// `delete_tasks` is set. Returns the number of tasks moved or deleted.
pub fn delete_list(db: &Db, uid: &str, id: &str, delete_tasks: bool) -> Result<(TaskList, usize), AppError> {
    if id == INBOX {
        return Err(AppError::BadRequest("the Inbox cannot be deleted".into()));
    }
    let list = get_list(db, uid, id)?.ok_or_else(|| AppError::NotFound("List not found".into()))?;
    let ids = task_ids_in_list(db, uid, id)?;
    let n = if delete_tasks {
        db.execute(
            "DELETE FROM tasks_subtasks WHERE user_id = ?1 AND task_id IN (SELECT id FROM tasks_items WHERE user_id = ?1 AND list_id = ?2)",
            &[t(uid), t(id)],
        )?;
        db.execute("DELETE FROM tasks_items WHERE user_id = ?1 AND list_id = ?2", &[t(uid), t(id)])?
    } else {
        let base = max_position(db, uid, INBOX)? + 1;
        db.execute(
            "UPDATE tasks_items SET list_id = ?1, position = position + ?2, updated_at = datetime('now') WHERE user_id = ?3 AND list_id = ?4",
            &[t(INBOX), Value::Int(base), t(uid), t(id)],
        )?
    };
    db.execute("DELETE FROM tasks_lists WHERE id = ?1 AND user_id = ?2", &[t(id), t(uid)])?;
    if delete_tasks {
        crate::search::gone(uid, ids);
    } else {
        crate::search::refresh(db, uid, &ids);
    }
    Ok((list, n))
}

fn task_ids_in_list(db: &Db, uid: &str, list_id: &str) -> Result<Vec<String>, AppError> {
    let rows = db.query("SELECT id FROM tasks_items WHERE user_id = ?1 AND list_id = ?2", &[t(uid), t(list_id)])?;
    Ok(rows.iter().map(|r| as_text(&r[0])).collect())
}

pub fn reorder_lists(db: &Db, uid: &str, ids: &[String]) -> Result<(), AppError> {
    for (i, id) in ids.iter().filter(|id| id.as_str() != INBOX).enumerate() {
        db.execute(
            "UPDATE tasks_lists SET position = ?1 WHERE id = ?2 AND user_id = ?3",
            &[Value::Int(i as i64), t(id), t(uid)],
        )?;
    }
    Ok(())
}

/* ── Tasks ─────────────────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq)]
pub struct Subtask {
    pub id: String,
    pub title: String,
    pub done: bool,
}

#[derive(Debug, Clone)]
pub struct Task {
    pub id: String,
    pub list_id: String,
    pub title: String,
    pub notes: String,
    pub due_date: String,
    pub due_time: String,
    pub priority: i64,
    pub repeat_unit: String,
    pub repeat_interval: i64,
    pub remind_at: String,
    pub completed_at: String,
    pub position: i64,
    pub created_at: String,
    pub updated_at: String,
    pub list_name: String,
    pub list_color: String,
    pub spawned_id: String,
    pub subtasks: Vec<Subtask>,
}

const COLS: &str = "t.id, t.list_id, t.title, t.notes, t.due_date, t.due_time, t.priority, t.repeat_unit, \
    t.repeat_interval, t.remind_at, t.completed_at, t.position, t.created_at, t.updated_at, \
    COALESCE(l.name, ''), COALESCE(l.color, ''), t.spawned_id";
const FROM: &str = "tasks_items t LEFT JOIN tasks_lists l ON l.id = t.list_id AND l.user_id = t.user_id";

fn row_task(r: &[Value]) -> Task {
    let list_id = as_text(&r[1]);
    let mut list_name = as_text(&r[14]);
    if list_id == INBOX {
        list_name = "Inbox".into();
    }
    Task {
        id: as_text(&r[0]),
        list_id,
        title: as_text(&r[2]),
        notes: as_text(&r[3]),
        due_date: as_text(&r[4]),
        due_time: as_text(&r[5]),
        priority: as_int(&r[6]),
        repeat_unit: as_text(&r[7]),
        repeat_interval: as_int(&r[8]).max(1),
        remind_at: as_text(&r[9]),
        completed_at: as_text(&r[10]),
        position: as_int(&r[11]),
        created_at: as_text(&r[12]),
        updated_at: as_text(&r[13]),
        list_name,
        list_color: as_text(&r[15]),
        spawned_id: as_text(&r[16]),
        subtasks: Vec::new(),
    }
}

pub fn priority_label(p: i64) -> &'static str {
    match p {
        1 => "low",
        2 => "medium",
        3 => "high",
        _ => "none",
    }
}

impl Task {
    pub fn is_done(&self) -> bool {
        !self.completed_at.is_empty()
    }

    pub fn is_overdue(&self, now: NaiveDateTime) -> bool {
        if self.is_done() || self.due_date.is_empty() {
            return false;
        }
        let today = fmt_date(now.date());
        let hm = now.format("%H:%M").to_string();
        self.due_date < today || (self.due_date == today && !self.due_time.is_empty() && self.due_time < hm)
    }

    pub fn to_json(&self, now: NaiveDateTime) -> Json {
        let done = self.subtasks.iter().filter(|s| s.done).count();
        json!({
            "task_id": self.id,
            "list_id": self.list_id,
            "list_name": self.list_name,
            "list_color": self.list_color,
            "title": self.title,
            "notes": self.notes,
            "due_date": self.due_date,
            "due_time": self.due_time,
            "priority": self.priority,
            "priority_label": priority_label(self.priority),
            "repeat": if self.repeat_unit.is_empty() {
                Json::Null
            } else {
                json!({ "unit": self.repeat_unit, "interval": self.repeat_interval })
            },
            "remind_at": self.remind_at,
            "completed": self.is_done(),
            "completed_at": self.completed_at,
            "overdue": self.is_overdue(now),
            "position": self.position,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "subtasks": self.subtasks.iter().map(|s| json!({
                "subtask_id": s.id, "title": s.title, "done": s.done,
            })).collect::<Vec<_>>(),
            "subtasks_done": done,
            "subtasks_total": self.subtasks.len(),
        })
    }
}

fn attach_subtasks(db: &Db, uid: &str, tasks: &mut [Task]) -> Result<(), AppError> {
    if tasks.is_empty() {
        return Ok(());
    }
    let mut by_task: HashMap<String, Vec<Subtask>> = HashMap::new();
    for chunk in tasks.chunks(400) {
        let marks: Vec<String> = (0..chunk.len()).map(|i| format!("?{}", i + 2)).collect();
        let mut params = vec![t(uid)];
        params.extend(chunk.iter().map(|task| t(&task.id)));
        let rows = db.query(
            &format!(
                "SELECT task_id, id, title, done FROM tasks_subtasks WHERE user_id = ?1 AND task_id IN ({}) ORDER BY position, rowid",
                marks.join(", ")
            ),
            &params,
        )?;
        for r in rows {
            by_task.entry(as_text(&r[0])).or_default().push(Subtask {
                id: as_text(&r[1]),
                title: as_text(&r[2]),
                done: as_int(&r[3]) != 0,
            });
        }
    }
    for task in tasks.iter_mut() {
        task.subtasks = by_task.remove(&task.id).unwrap_or_default();
    }
    Ok(())
}

pub fn get_task(db: &Db, uid: &str, id: &str) -> Result<Option<Task>, AppError> {
    let rows = db.query(
        &format!("SELECT {COLS} FROM {FROM} WHERE t.id = ?1 AND t.user_id = ?2"),
        &[t(id), t(uid)],
    )?;
    let mut tasks: Vec<Task> = rows.iter().map(|r| row_task(r)).collect();
    attach_subtasks(db, uid, &mut tasks)?;
    Ok(tasks.into_iter().next())
}

/// Which tasks to list.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// today | upcoming | overdue | completed | all | "" (none).
    pub view: String,
    pub list_id: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub query: Option<String>,
    pub include_completed: bool,
    pub limit: i64,
}

pub const VIEWS: &[&str] = &["today", "upcoming", "overdue", "completed", "all"];

pub fn query_tasks(db: &Db, uid: &str, f: &Filter, now: NaiveDateTime) -> Result<Vec<Task>, AppError> {
    let today = fmt_date(now.date());
    let hm = now.format("%H:%M").to_string();
    let mut wh = vec!["t.user_id = ?1".to_string()];
    let mut params = vec![t(uid)];
    let push = |params: &mut Vec<Value>, v: Value| -> String {
        params.push(v);
        format!("?{}", params.len())
    };

    let order;
    match f.view.as_str() {
        "today" => {
            let p = push(&mut params, t(&today));
            wh.push(format!("t.completed_at = '' AND t.due_date != '' AND t.due_date <= {p}"));
            order = "t.due_date, t.due_time = '', t.due_time, t.priority DESC, t.position";
        }
        "overdue" => {
            let p = push(&mut params, t(&today));
            let q = push(&mut params, t(&hm));
            wh.push(format!(
                "t.completed_at = '' AND t.due_date != '' AND (t.due_date < {p} OR (t.due_date = {p} AND t.due_time != '' AND t.due_time < {q}))"
            ));
            order = "t.due_date, t.due_time = '', t.due_time, t.priority DESC, t.position";
        }
        "upcoming" => {
            let p = push(&mut params, t(&today));
            wh.push(format!("t.completed_at = '' AND t.due_date > {p}"));
            order = "t.due_date, t.due_time = '', t.due_time, t.priority DESC, t.position";
        }
        "completed" => {
            wh.push("t.completed_at != ''".into());
            order = "t.completed_at DESC";
        }
        "all" | "" => {
            if !f.include_completed {
                wh.push("t.completed_at = ''".into());
            }
            order = if f.list_id.is_some() {
                "t.completed_at != '', t.position, t.created_at"
            } else {
                "t.completed_at != '', t.due_date = '', t.due_date, t.due_time = '', t.due_time, t.position"
            };
        }
        other => {
            return Err(AppError::BadRequest(format!(
                "unknown view \"{other}\": use {}",
                VIEWS.join(", ")
            )))
        }
    }
    if let Some(l) = &f.list_id {
        let p = push(&mut params, t(l));
        wh.push(format!("t.list_id = {p}"));
    }
    if let Some(from) = &f.from {
        let p = push(&mut params, t(from));
        wh.push(format!("t.due_date != '' AND t.due_date >= {p}"));
    }
    if let Some(to) = &f.to {
        let p = push(&mut params, t(to));
        wh.push(format!("t.due_date != '' AND t.due_date <= {p}"));
    }
    if let Some(q) = f.query.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        let p = push(&mut params, t(&q.to_lowercase()));
        wh.push(format!("(instr(lower(t.title), {p}) > 0 OR instr(lower(t.notes), {p}) > 0)"));
    }
    let limit = if f.limit <= 0 { 500 } else { f.limit.min(2000) };
    let lp = push(&mut params, Value::Int(limit));
    let sql = format!("SELECT {COLS} FROM {FROM} WHERE {} ORDER BY {order} LIMIT {lp}", wh.join(" AND "));
    let rows = db.query(&sql, &params)?;
    let mut tasks: Vec<Task> = rows.iter().map(|r| row_task(r)).collect();
    attach_subtasks(db, uid, &mut tasks)?;
    Ok(tasks)
}

/// Open counts per smart view and per list, for the sidebar.
pub fn counts(db: &Db, uid: &str, now: NaiveDateTime) -> Result<Json, AppError> {
    let today = fmt_date(now.date());
    let hm = now.format("%H:%M").to_string();
    let rows = db.query(
        "SELECT \
           SUM(CASE WHEN completed_at = '' AND due_date != '' AND due_date <= ?2 THEN 1 ELSE 0 END), \
           SUM(CASE WHEN completed_at = '' AND due_date != '' AND (due_date < ?2 OR (due_date = ?2 AND due_time != '' AND due_time < ?3)) THEN 1 ELSE 0 END), \
           SUM(CASE WHEN completed_at = '' AND due_date > ?2 THEN 1 ELSE 0 END), \
           SUM(CASE WHEN completed_at != '' THEN 1 ELSE 0 END), \
           SUM(CASE WHEN completed_at = '' THEN 1 ELSE 0 END) \
         FROM tasks_items WHERE user_id = ?1",
        &[t(uid), t(&today), t(&hm)],
    )?;
    let r = rows.first().cloned().unwrap_or_default();
    let n = |i: usize| r.get(i).map(as_int).unwrap_or(0);
    let mut per_list = serde_json::Map::new();
    for row in db.query(
        "SELECT list_id, COUNT(*) FROM tasks_items WHERE user_id = ?1 AND completed_at = '' GROUP BY list_id",
        &[t(uid)],
    )? {
        per_list.insert(as_text(&row[0]), json!(as_int(&row[1])));
    }
    Ok(json!({
        "today": n(0), "overdue": n(1), "upcoming": n(2), "completed": n(3), "all": n(4),
        "lists": per_list,
    }))
}

fn max_position(db: &Db, uid: &str, list_id: &str) -> Result<i64, AppError> {
    let rows = db.query(
        "SELECT COALESCE(MAX(position), -1) FROM tasks_items WHERE user_id = ?1 AND list_id = ?2",
        &[t(uid), t(list_id)],
    )?;
    Ok(rows.first().map(|r| as_int(&r[0])).unwrap_or(-1))
}

/// The moment "remind at due" means: the due time, or 09:00 on a day
/// without one. `None` without a due date.
pub fn due_moment(due_date: &str, due_time: &str) -> Option<String> {
    if due_date.is_empty() {
        return None;
    }
    let time = if due_time.is_empty() { "09:00" } else { due_time };
    Some(format!("{due_date}T{time}"))
}

/// A time without a date is the next time the clock shows it.
fn date_for_time(due_time: &str, now: NaiveDateTime) -> String {
    let hm = now.format("%H:%M").to_string();
    if due_time > hm.as_str() {
        fmt_date(now.date())
    } else {
        fmt_date(now.date() + Duration::days(1))
    }
}

fn replace_subtasks(db: &Db, uid: &str, task_id: &str, subtasks: &[SubtaskIn]) -> Result<(), AppError> {
    db.execute("DELETE FROM tasks_subtasks WHERE task_id = ?1 AND user_id = ?2", &[t(task_id), t(uid)])?;
    for (i, s) in subtasks.iter().enumerate() {
        let id = s
            .id
            .clone()
            .filter(|id| !id.is_empty() && id.len() <= 64)
            .unwrap_or_else(new_id);
        db.execute(
            "INSERT OR REPLACE INTO tasks_subtasks (id, task_id, user_id, title, done, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            &[t(&id), t(task_id), t(uid), t(&s.title), Value::Int(s.done as i64), Value::Int(i as i64)],
        )?;
    }
    Ok(())
}

pub fn create_task(db: &Db, uid: &str, input: &TaskInput, now: NaiveDateTime) -> Result<Task, AppError> {
    let title = input.title.clone().unwrap_or_default();
    if title.trim().is_empty() {
        return Err(AppError::BadRequest("title required".into()));
    }
    let list_id = input.list_id.clone().unwrap_or_else(|| INBOX.into());
    if list_id != INBOX && get_list(db, uid, &list_id)?.is_none() {
        return Err(AppError::NotFound("List not found".into()));
    }
    let due_time = input.due_time.clone().unwrap_or_default();
    let mut due_date = input.due_date.clone().unwrap_or_default();
    if due_date.is_empty() && !due_time.is_empty() {
        due_date = date_for_time(&due_time, now);
    }
    let (repeat_unit, repeat_interval) = input.repeat.clone().unwrap_or_default();
    if !repeat_unit.is_empty() && due_date.is_empty() {
        due_date = fmt_date(now.date());
    }
    let remind_at = match &input.remind {
        Some(Remind::Off) => String::new(),
        Some(Remind::At(m)) => m.clone(),
        Some(Remind::AtDue) => due_moment(&due_date, &due_time)
            .ok_or_else(|| AppError::BadRequest("a reminder at the due time needs a due date".into()))?,
        // A task with a time reminds at that time unless told otherwise.
        None if !due_time.is_empty() => due_moment(&due_date, &due_time).unwrap_or_default(),
        None => String::new(),
    };
    let id = new_id();
    let position = max_position(db, uid, &list_id)? + 1;
    db.execute(
        "INSERT INTO tasks_items (id, user_id, list_id, title, notes, due_date, due_time, priority, repeat_unit, \
         repeat_interval, remind_at, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        &[
            t(&id),
            t(uid),
            t(&list_id),
            t(title.trim()),
            t(input.notes.as_deref().unwrap_or("")),
            t(&due_date),
            t(&due_time),
            Value::Int(input.priority.unwrap_or(0)),
            t(&repeat_unit),
            Value::Int(repeat_interval.max(1)),
            t(&remind_at),
            Value::Int(position),
        ],
    )?;
    if let Some(subs) = &input.subtasks {
        replace_subtasks(db, uid, &id, subs)?;
    }
    let task = get_task(db, uid, &id)?.ok_or_else(|| AppError::Internal("task vanished after insert".into()))?;
    crate::search::changed(uid, &[&task]);
    Ok(task)
}

pub fn update_task(db: &Db, uid: &str, id: &str, input: &TaskInput, now: NaiveDateTime) -> Result<Task, AppError> {
    let cur = get_task(db, uid, id)?.ok_or_else(|| AppError::NotFound("Task not found".into()))?;
    let title = match &input.title {
        Some(t) if !t.trim().is_empty() => t.trim().to_string(),
        Some(_) => return Err(AppError::BadRequest("title cannot be empty".into())),
        None => cur.title.clone(),
    };
    let notes = input.notes.clone().unwrap_or_else(|| cur.notes.clone());
    let due_time = input.due_time.clone().unwrap_or_else(|| cur.due_time.clone());
    let mut due_date = input.due_date.clone().unwrap_or_else(|| cur.due_date.clone());
    if due_date.is_empty() && !due_time.is_empty() {
        due_date = date_for_time(&due_time, now);
    }
    let (repeat_unit, repeat_interval) =
        input.repeat.clone().unwrap_or_else(|| (cur.repeat_unit.clone(), cur.repeat_interval));
    if !repeat_unit.is_empty() && due_date.is_empty() {
        due_date = fmt_date(now.date());
    }
    let priority = input.priority.unwrap_or(cur.priority);
    let remind_at = match &input.remind {
        Some(Remind::Off) => String::new(),
        Some(Remind::At(m)) => m.clone(),
        Some(Remind::AtDue) => due_moment(&due_date, &due_time)
            .ok_or_else(|| AppError::BadRequest("a reminder at the due time needs a due date".into()))?,
        None => {
            // A reminder that was "at the due time" follows the due time.
            let old_due = due_moment(&cur.due_date, &cur.due_time);
            if !cur.remind_at.is_empty() && old_due.as_deref() == Some(cur.remind_at.as_str()) {
                due_moment(&due_date, &due_time).unwrap_or_default()
            } else if cur.remind_at.is_empty() && cur.due_time.is_empty() && !due_time.is_empty() && input.due_time.is_some() {
                // Giving a task a time turns its reminder on, as on create.
                due_moment(&due_date, &due_time).unwrap_or_default()
            } else {
                cur.remind_at.clone()
            }
        }
    };
    let list_id = input.list_id.clone().unwrap_or_else(|| cur.list_id.clone());
    if list_id != INBOX && list_id != cur.list_id && get_list(db, uid, &list_id)?.is_none() {
        return Err(AppError::NotFound("List not found".into()));
    }
    let position = if list_id != cur.list_id { max_position(db, uid, &list_id)? + 1 } else { cur.position };
    let reminder_changed = remind_at != cur.remind_at;
    db.execute(
        "UPDATE tasks_items SET title = ?1, notes = ?2, due_date = ?3, due_time = ?4, priority = ?5, repeat_unit = ?6, \
         repeat_interval = ?7, remind_at = ?8, list_id = ?9, position = ?10, \
         reminder_fired = CASE WHEN ?11 THEN 0 ELSE reminder_fired END, \
         reminder_shown = CASE WHEN ?11 THEN 0 ELSE reminder_shown END, \
         updated_at = datetime('now') WHERE id = ?12 AND user_id = ?13",
        &[
            t(&title),
            t(&notes),
            t(&due_date),
            t(&due_time),
            Value::Int(priority.clamp(0, 3)),
            t(&repeat_unit),
            Value::Int(repeat_interval.max(1)),
            t(&remind_at),
            t(&list_id),
            Value::Int(position),
            Value::Int(reminder_changed as i64),
            t(id),
            t(uid),
        ],
    )?;
    if let Some(subs) = &input.subtasks {
        replace_subtasks(db, uid, id, subs)?;
    }
    let task = get_task(db, uid, id)?.ok_or_else(|| AppError::NotFound("Task not found".into()))?;
    crate::search::changed(uid, &[&task]);
    Ok(task)
}

pub fn delete_task(db: &Db, uid: &str, id: &str) -> Result<Task, AppError> {
    let task = get_task(db, uid, id)?.ok_or_else(|| AppError::NotFound("Task not found".into()))?;
    db.execute("DELETE FROM tasks_subtasks WHERE task_id = ?1 AND user_id = ?2", &[t(id), t(uid)])?;
    db.execute("DELETE FROM tasks_items WHERE id = ?1 AND user_id = ?2", &[t(id), t(uid)])?;
    crate::search::gone(uid, vec![id.to_string()]);
    Ok(task)
}

/// Complete (or reopen) a task. Completing a repeating task also creates
/// its next occurrence, returned second; reopening it removes that
/// occurrence again (undo).
pub fn set_completed(
    db: &Db,
    uid: &str,
    id: &str,
    done: bool,
    now: NaiveDateTime,
) -> Result<(Task, Option<Task>), AppError> {
    let cur = get_task(db, uid, id)?.ok_or_else(|| AppError::NotFound("Task not found".into()))?;
    if done {
        if cur.is_done() {
            let next = if cur.spawned_id.is_empty() { None } else { get_task(db, uid, &cur.spawned_id)? };
            return Ok((cur, next));
        }
        let stamp = chrono::Local::now().naive_local().format("%Y-%m-%dT%H:%M:%S").to_string();
        let mut next_id = String::new();
        if !cur.repeat_unit.is_empty() {
            let base = parse_date(&cur.due_date).unwrap_or(now.date());
            if let Some(next_date) = next_due(base, &cur.repeat_unit, cur.repeat_interval, now.date()) {
                let shift = next_date - base;
                let remind = parse_moment(&cur.remind_at).map(|m| fmt_moment(m + shift)).unwrap_or_default();
                let subtasks: Vec<SubtaskIn> = cur
                    .subtasks
                    .iter()
                    .map(|s| SubtaskIn { id: None, title: s.title.clone(), done: false })
                    .collect();
                next_id = new_id();
                db.execute(
                    "INSERT INTO tasks_items (id, user_id, list_id, title, notes, due_date, due_time, priority, repeat_unit, \
                     repeat_interval, remind_at, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    &[
                        t(&next_id),
                        t(uid),
                        t(&cur.list_id),
                        t(&cur.title),
                        t(&cur.notes),
                        t(&fmt_date(next_date)),
                        t(&cur.due_time),
                        Value::Int(cur.priority),
                        t(&cur.repeat_unit),
                        Value::Int(cur.repeat_interval),
                        t(&remind),
                        Value::Int(cur.position),
                    ],
                )?;
                replace_subtasks(db, uid, &next_id, &subtasks)?;
            }
        }
        db.execute(
            "UPDATE tasks_items SET completed_at = ?1, spawned_id = ?2, updated_at = datetime('now') WHERE id = ?3 AND user_id = ?4",
            &[t(&stamp), t(&next_id), t(id), t(uid)],
        )?;
        let next = if next_id.is_empty() { None } else { get_task(db, uid, &next_id)? };
        let task = get_task(db, uid, id)?.ok_or_else(|| AppError::NotFound("Task not found".into()))?;
        let mut touched = vec![&task];
        touched.extend(next.as_ref());
        crate::search::changed(uid, &touched);
        Ok((task, next))
    } else {
        if !cur.spawned_id.is_empty() {
            db.execute("DELETE FROM tasks_subtasks WHERE task_id = ?1 AND user_id = ?2", &[t(&cur.spawned_id), t(uid)])?;
            db.execute("DELETE FROM tasks_items WHERE id = ?1 AND user_id = ?2", &[t(&cur.spawned_id), t(uid)])?;
            crate::search::gone(uid, vec![cur.spawned_id.clone()]);
        }
        // A reminder still ahead fires again after a reopen.
        let ahead = !cur.remind_at.is_empty() && cur.remind_at > fmt_moment(now);
        db.execute(
            "UPDATE tasks_items SET completed_at = '', spawned_id = '', \
             reminder_fired = CASE WHEN ?1 THEN 0 ELSE reminder_fired END, \
             reminder_shown = CASE WHEN ?1 THEN 0 ELSE reminder_shown END, \
             updated_at = datetime('now') WHERE id = ?2 AND user_id = ?3",
            &[Value::Int(ahead as i64), t(id), t(uid)],
        )?;
        let task = get_task(db, uid, id)?.ok_or_else(|| AppError::NotFound("Task not found".into()))?;
        crate::search::changed(uid, &[&task]);
        Ok((task, None))
    }
}

/// Give tasks the order of `ids` (drag to reorder). With `list_id`, they
/// are also moved into that list.
pub fn reorder(db: &Db, uid: &str, ids: &[String], list_id: Option<&str>) -> Result<usize, AppError> {
    if let Some(l) = list_id {
        if l != INBOX && get_list(db, uid, l)?.is_none() {
            return Err(AppError::NotFound("List not found".into()));
        }
    }
    let mut n = 0;
    for (i, id) in ids.iter().enumerate() {
        n += match list_id {
            Some(l) => db.execute(
                "UPDATE tasks_items SET position = ?1, list_id = ?2, updated_at = datetime('now') WHERE id = ?3 AND user_id = ?4",
                &[Value::Int(i as i64), t(l), t(id), t(uid)],
            )?,
            None => db.execute(
                "UPDATE tasks_items SET position = ?1 WHERE id = ?2 AND user_id = ?3",
                &[Value::Int(i as i64), t(id), t(uid)],
            )?,
        };
    }
    if list_id.is_some() {
        // Dragged into another list: the subtitle names the list.
        crate::search::refresh(db, uid, ids);
    }
    Ok(n)
}

/// Resolve a task reference: its id, its exact title (case-insensitive,
/// open tasks first), or a unique partial title match among open tasks.
pub fn resolve_task(db: &Db, uid: &str, id_or_title: &str) -> Result<Option<String>, AppError> {
    let v = id_or_title.trim();
    if v.is_empty() {
        return Ok(None);
    }
    let by_id = db.query("SELECT id FROM tasks_items WHERE id = ?1 AND user_id = ?2", &[t(v), t(uid)])?;
    if let Some(r) = by_id.first() {
        return Ok(Some(as_text(&r[0])));
    }
    let exact = db.query(
        "SELECT id FROM tasks_items WHERE user_id = ?1 AND lower(title) = lower(?2) \
         ORDER BY completed_at != '', updated_at DESC LIMIT 1",
        &[t(uid), t(v)],
    )?;
    if let Some(r) = exact.first() {
        return Ok(Some(as_text(&r[0])));
    }
    let partial = db.query(
        "SELECT id FROM tasks_items WHERE user_id = ?1 AND completed_at = '' AND instr(lower(title), lower(?2)) > 0 LIMIT 2",
        &[t(uid), t(v)],
    )?;
    Ok(if partial.len() == 1 { Some(as_text(&partial[0][0])) } else { None })
}

/* ── Reminders ─────────────────────────────────────────────────── */

/// Mark every reminder whose moment has come as fired. Reminders more than
/// a day late are fired silently (marked shown too). Returns how many
/// became due for a notification.
pub fn fire_due_reminders(db: &Db, now: NaiveDateTime) -> Result<usize, AppError> {
    let now_s = fmt_moment(now);
    let stale = fmt_moment(now - Duration::hours(STALE_REMINDER_HOURS));
    db.execute(
        "UPDATE tasks_items SET reminder_fired = 1, reminder_shown = 1 \
         WHERE reminder_fired = 0 AND remind_at != '' AND remind_at < ?1 AND completed_at = ''",
        &[t(&stale)],
    )?;
    db.execute(
        "UPDATE tasks_items SET reminder_fired = 1 \
         WHERE reminder_fired = 0 AND remind_at != '' AND remind_at <= ?1 AND completed_at = ''",
        &[t(&now_s)],
    )
}

/// The earliest reminder still to fire, if any.
pub fn next_reminder(db: &Db) -> Result<Option<NaiveDateTime>, AppError> {
    let rows = db.query(
        "SELECT MIN(remind_at) FROM tasks_items WHERE reminder_fired = 0 AND remind_at != '' AND completed_at = ''",
        &[],
    )?;
    Ok(rows.first().and_then(|r| parse_moment(&as_text(&r[0]))))
}

/// Fired reminders a desktop has not shown yet.
pub fn pending_reminders(db: &Db, uid: &str) -> Result<Vec<Task>, AppError> {
    let rows = db.query(
        &format!(
            "SELECT {COLS} FROM {FROM} WHERE t.user_id = ?1 AND t.reminder_fired = 1 AND t.reminder_shown = 0 \
             AND t.completed_at = '' ORDER BY t.remind_at LIMIT 20"
        ),
        &[t(uid)],
    )?;
    let mut tasks: Vec<Task> = rows.iter().map(|r| row_task(r)).collect();
    attach_subtasks(db, uid, &mut tasks)?;
    Ok(tasks)
}

/// Every user's fired reminders no desktop has shown yet, as
/// `(user_id, task)`, for the scheduler's push.
pub fn pending_reminders_all(db: &Db) -> Result<Vec<(String, Task)>, AppError> {
    let rows = db.query(
        "SELECT DISTINCT user_id FROM tasks_items WHERE reminder_fired = 1 AND reminder_shown = 0 AND completed_at = ''",
        &[],
    )?;
    let mut out = Vec::new();
    for r in &rows {
        let uid = as_text(&r[0]);
        for task in pending_reminders(db, &uid)? {
            out.push((uid.clone(), task));
        }
    }
    Ok(out)
}

pub fn ack_reminders(db: &Db, uid: &str, ids: &[String]) -> Result<usize, AppError> {
    let mut n = 0;
    for id in ids {
        n += db.execute(
            "UPDATE tasks_items SET reminder_shown = 1 WHERE id = ?1 AND user_id = ?2",
            &[t(id), t(uid)],
        )?;
    }
    Ok(n)
}

pub fn snooze(db: &Db, uid: &str, id: &str, minutes: i64, now: NaiveDateTime) -> Result<Task, AppError> {
    let at = fmt_moment(now + Duration::minutes(minutes.clamp(1, 7 * 24 * 60)));
    let n = db.execute(
        "UPDATE tasks_items SET remind_at = ?1, reminder_fired = 0, reminder_shown = 0, updated_at = datetime('now') \
         WHERE id = ?2 AND user_id = ?3",
        &[t(&at), t(id), t(uid)],
    )?;
    if n == 0 {
        return Err(AppError::NotFound("Task not found".into()));
    }
    get_task(db, uid, id)?.ok_or_else(|| AppError::NotFound("Task not found".into()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::input::TaskInput;
    use chrono::NaiveDate;

    pub fn db() -> Db {
        let db = Db::open(":memory:").unwrap();
        let sql: String = include_str!("../migrations/001_init.sql")
            .lines()
            .filter(|l| !l.trim_start().starts_with("--"))
            .collect::<Vec<_>>()
            .join("\n");
        for stmt in sql.split(';').filter(|s| !s.trim().is_empty()) {
            db.execute(stmt, &[]).unwrap();
        }
        db
    }

    /// Saturday 5 December 2026, 10:00.
    pub fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 5).unwrap().and_hms_opt(10, 0, 0).unwrap()
    }

    fn input(v: serde_json::Value, db: &Db) -> TaskInput {
        TaskInput::from_json(&v, db, "u1", now()).unwrap()
    }

    #[test]
    fn quick_add_files_into_a_new_list() {
        let db = db();
        let task = create_task(&db, "u1", &input(json!({"quick": "buy milk tomorrow 9am !high #shopping"}), &db), now()).unwrap();
        assert_eq!(task.title, "buy milk");
        assert_eq!(task.due_date, "2026-12-06");
        assert_eq!(task.due_time, "09:00");
        assert_eq!(task.priority, 3);
        assert_eq!(task.list_name, "shopping");
        // A timed task reminds at its time.
        assert_eq!(task.remind_at, "2026-12-06T09:00");
        // The list was created once; a second #shopping reuses it.
        let again = create_task(&db, "u1", &input(json!({"quick": "eggs #Shopping"}), &db), now()).unwrap();
        assert_eq!(again.list_id, task.list_id);
        assert_eq!(lists(&db, "u1").unwrap().len(), 2);
    }

    #[test]
    fn views_and_counts() {
        let db = db();
        let mk = |v: serde_json::Value| create_task(&db, "u1", &input(v, &db), now()).unwrap();
        mk(json!({"title": "late", "due": "2026-12-01"}));
        mk(json!({"title": "today", "due": "today"}));
        mk(json!({"title": "earlier today", "due": "today", "time": "08:00"}));
        mk(json!({"title": "later", "due": "2026-12-20"}));
        mk(json!({"title": "someday"}));
        let names = |view: &str| -> Vec<String> {
            let f = Filter { view: view.into(), ..Default::default() };
            query_tasks(&db, "u1", &f, now()).unwrap().into_iter().map(|t| t.title).collect()
        };
        assert_eq!(names("today"), ["late", "earlier today", "today"]);
        assert_eq!(names("overdue"), ["late", "earlier today"]);
        assert_eq!(names("upcoming"), ["later"]);
        assert_eq!(names("all").len(), 5);
        let c = counts(&db, "u1", now()).unwrap();
        assert_eq!(c["today"], 3);
        assert_eq!(c["overdue"], 2);
        assert_eq!(c["upcoming"], 1);
        assert_eq!(c["lists"]["inbox"], 5);
        // Another user sees nothing.
        assert_eq!(counts(&db, "u2", now()).unwrap()["all"], 0);
    }

    #[test]
    fn range_for_the_calendar() {
        let db = db();
        create_task(&db, "u1", &input(json!({"title": "a", "due": "2026-12-10"}), &db), now()).unwrap();
        let b = create_task(&db, "u1", &input(json!({"title": "b", "due": "2026-12-12"}), &db), now()).unwrap();
        create_task(&db, "u1", &input(json!({"title": "c", "due": "2027-01-02"}), &db), now()).unwrap();
        set_completed(&db, "u1", &b.id, true, now()).unwrap();
        let f = Filter {
            from: Some("2026-12-01".into()),
            to: Some("2026-12-31".into()),
            include_completed: true,
            ..Default::default()
        };
        let got: Vec<_> = query_tasks(&db, "u1", &f, now()).unwrap().into_iter().map(|t| (t.title.clone(), t.is_done())).collect();
        assert_eq!(got, [("a".to_string(), false), ("b".to_string(), true)]);
    }

    #[test]
    fn repeating_completion_and_undo() {
        let db = db();
        let task = create_task(
            &db,
            "u1",
            &input(json!({"title": "water", "due": "2026-12-05", "time": "18:00", "repeat": "weekly", "subtasks": ["a", "b"]}), &db),
            now(),
        )
        .unwrap();
        let (done, next) = set_completed(&db, "u1", &task.id, true, now()).unwrap();
        assert!(done.is_done());
        let next = next.expect("next occurrence");
        assert_eq!(next.due_date, "2026-12-12");
        assert_eq!(next.remind_at, "2026-12-12T18:00");
        assert_eq!(next.subtasks.len(), 2);
        assert!(next.subtasks.iter().all(|s| !s.done));
        // Undo removes the occurrence it created.
        let (open, _) = set_completed(&db, "u1", &task.id, false, now()).unwrap();
        assert!(!open.is_done());
        assert!(get_task(&db, "u1", &next.id).unwrap().is_none());
    }



    #[test]
    fn lists_reorder_and_delete() {
        let db = db();
        let home = create_list(&db, "u1", "Home", "green", "ui/home").unwrap();
        let work = create_list(&db, "u1", "Work", "blue", "").unwrap();
        assert!(create_list(&db, "u1", "home", "", "").is_err());
        assert!(create_list(&db, "u1", "Inbox", "", "").is_err());
        assert!(create_list(&db, "u1", "X", "neon", "").is_err());
        reorder_lists(&db, "u1", &[work.id.clone(), home.id.clone()]).unwrap();
        let names: Vec<_> = lists(&db, "u1").unwrap().into_iter().map(|l| l.name).collect();
        assert_eq!(names, ["Inbox", "Work", "Home"]);
        let a = create_task(&db, "u1", &input(json!({"title": "a", "list": "Home"}), &db), now()).unwrap();
        let b = create_task(&db, "u1", &input(json!({"title": "b", "list": home.id}), &db), now()).unwrap();
        reorder(&db, "u1", &[b.id.clone(), a.id.clone()], None).unwrap();
        let f = Filter { list_id: Some(home.id.clone()), ..Default::default() };
        let order: Vec<_> = query_tasks(&db, "u1", &f, now()).unwrap().into_iter().map(|t| t.title).collect();
        assert_eq!(order, ["b", "a"]);
        // Move between lists.
        let moved = update_task(&db, "u1", &a.id, &input(json!({"list": "Work"}), &db), now()).unwrap();
        assert_eq!(moved.list_id, work.id);
        // Deleting a list moves its tasks to the Inbox.
        let (_, n) = delete_list(&db, "u1", &home.id, false).unwrap();
        assert_eq!(n, 1);
        assert_eq!(get_task(&db, "u1", &b.id).unwrap().unwrap().list_id, INBOX);
        assert!(delete_list(&db, "u1", INBOX, false).is_err());
        assert_eq!(resolve_task(&db, "u1", "B").unwrap(), Some(b.id.clone()));
    }

    #[test]
    fn subtasks_replace_and_keep_ids() {
        let db = db();
        let task = create_task(&db, "u1", &input(json!({"title": "trip", "subtasks": ["pack", "tickets"]}), &db), now()).unwrap();
        let first = task.subtasks[0].id.clone();
        let updated = update_task(
            &db,
            "u1",
            &task.id,
            &input(json!({"subtasks": [{"subtask_id": first, "title": "pack", "done": true}, {"title": "passport"}]}), &db),
            now(),
        )
        .unwrap();
        assert_eq!(updated.subtasks.len(), 2);
        assert_eq!(updated.subtasks[0].id, first);
        assert!(updated.subtasks[0].done);
        assert_eq!(updated.subtasks[1].title, "passport");
    }
}
