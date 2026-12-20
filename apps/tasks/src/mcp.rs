//! `lite-tasks --mcp`: the Tasks tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Ported from LiteAura's tasks agent tools
//! (`plugins/tasks/src/tools`): same names, parameters and results, through
//! the same `store` the window uses, on the window's `tasks.db`. After a change
//! the window and the widgets are told to read the data again.

use std::cell::OnceCell;
use std::rc::Rc;

use lite_compat::{AppError, Db};
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_tasks_core::dates::{fmt_date, now_local};
use lite_tasks_core::input::{when_from, SubtaskIn, TaskInput};
use lite_tasks_core::store::{self, Filter, INBOX};
use lite_tasks_core::MIGRATIONS;
use serde_json::{json, Value};

use crate::{APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// The database, opened on the first call so `initialize` answers at once.
#[derive(Default)]
struct Ctx {
    db: OnceCell<Db>,
}

impl Ctx {
    fn db(&self) -> Result<&Db, ToolError> {
        if let Some(db) = self.db.get() {
            return Ok(db);
        }
        let path = lite_core::paths::data_dir("tasks").join("tasks.db");
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let db = Db::open_file(&path).map_err(|e| ToolError::new(format!("cannot open {}: {e}", path.display())))?;
        if let Err(e) = db.migrate(MIGRATIONS) {
            eprintln!("{APP}: migrations: {e}");
        }
        Ok(self.db.get_or_init(|| db))
    }
}

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Tasks");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// The data changed: the window and the widgets read it again.
fn changed() {
    lite_core::bus::send(APP, "refresh");
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// Wraps a handler that needs the database; `writes` tells the window after a success.
fn with_db(ctx: &Rc<Ctx>, writes: bool, f: fn(&Db, &Value) -> Result<Value, ToolError>) -> impl Fn(&Value) -> Result<Value, ToolError> {
    let ctx = ctx.clone();
    move |a| {
        let out = f(ctx.db()?, a)?;
        if writes {
            changed();
        }
        Ok(out)
    }
}

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx::default());
    let fields = || {
        json!({
            "title": { "type": "string" },
            "notes": { "type": "string" },
            "due": { "type": "string", "description": "YYYY-MM-DD, an ISO date-time or words (\"tomorrow\", \"next friday\")." },
            "time": { "type": "string", "description": "HH:MM (24-hour) or \"5pm\"." },
            "priority": { "type": "string", "enum": ["none", "low", "medium", "high"] },
            "list": { "type": "string", "description": "List name or id; a missing list is created." },
            "repeat": { "type": "string", "enum": ["none", "daily", "weekly", "monthly", "yearly"] },
            "repeat_interval": { "type": "integer", "minimum": 1, "description": "Every N units." },
            "remind": { "type": "boolean", "description": "Default: remind at the due time when there is one." },
            "remind_at": { "type": "string", "description": "Exact reminder moment, YYYY-MM-DDTHH:MM." },
            "subtasks": { "type": "array", "items": { "type": "string" }, "description": "The checklist." }
        })
    };
    let mut add_props = fields();
    add_props["quick"] = json!({ "type": "string", "description": "The user's own words (\"buy milk tomorrow 9am !high #shopping\"), parsed; other fields override." });
    add_props["tasks"] = json!({
        "type": "array",
        "items": { "type": ["object", "string"] },
        "description": "Several tasks at once (objects with the fields above, or titles); the other fields apply to each."
    });
    let mut update_props = fields();
    let up = update_props.as_object_mut().expect("object");
    up.insert("task_id".into(), json!({ "type": "string" }));
    up.insert("add_subtasks".into(), json!({ "type": "array", "items": { "type": "string" } }));
    up.insert("check_subtasks".into(), json!({ "type": "array", "items": { "type": "string" }, "description": "Subtask titles or ids." }));
    up.insert("uncheck_subtasks".into(), json!({ "type": "array", "items": { "type": "string" }, "description": "Subtask titles or ids." }));
    up.insert("snooze_minutes".into(), json!({ "type": "integer", "description": "Move the reminder this many minutes from now." }));
    up.insert("position".into(), json!({ "type": "integer", "minimum": 0, "description": "Place in its list, 0 = top." }));
    vec![
        Tool::new("tasks_add", with_db(&ctx, true, add))
            .title("Add task")
            .description("Add a to-do or a reminder (title, or quick). Returns the task with task_id, or tasks and count.")
            .aliases(&["add_task", "create_task", "new_task", "todo_add", "add_todo", "remind_me", "add_reminder"])
            .schema(json!({ "type": "object", "properties": add_props })),
        Tool::new("tasks_list", with_db(&ctx, false, list))
            .title("List tasks")
            .description("List tasks, with today's date. Without a view or dates: every open task.")
            .aliases(&["list_tasks", "todo_list", "tasks", "get_tasks", "list_todos"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "view": { "type": "string", "enum": ["today", "upcoming", "overdue", "completed", "all"], "description": "today includes overdue; upcoming is after today." },
                    "list": { "type": "string", "description": "List name or id." },
                    "from": { "type": "string", "description": "Due on or after (date or words)." },
                    "to": { "type": "string", "description": "Due on or before." },
                    "date": { "type": "string", "description": "Due on this day." },
                    "query": { "type": "string", "description": "Searches titles and notes." },
                    "include_completed": { "type": "boolean" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 100 }
                }
            }))
            .read_only(),
        Tool::new("tasks_complete", with_db(&ctx, true, complete))
            .title("Complete task")
            .description("Mark a task done, or reopen it with undo. A repeating task gets its next occurrence (returned as next).")
            .aliases(&["complete_task", "finish_task", "done_task", "check_task", "task_done"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "task_ids": { "type": "array", "items": { "type": "string" }, "description": "Several tasks." },
                    "undo": { "type": "boolean" }
                }
            }))
            .idempotent(),
        Tool::new("tasks_update", with_db(&ctx, true, update))
            .title("Update task")
            .description("Change a task: only the fields passed change; \"\" clears one, repeat none stops repeating, remind false drops the reminder.")
            .aliases(&["update_task", "edit_task", "move_task", "reschedule_task", "snooze_task"])
            .schema(json!({ "type": "object", "properties": update_props, "required": ["task_id"] })),
        Tool::new("tasks_delete", with_db(&ctx, true, delete))
            .title("Delete task")
            .description("Permanently delete a task; needs confirm true. To mark it done use tasks_complete.")
            .aliases(&["delete_task", "remove_task"])
            .schema(json!({
                "type": "object",
                "properties": { "task_id": { "type": "string" }, "confirm": { "type": "boolean" } },
                "required": ["task_id"]
            }))
            .destructive(),
        Tool::new("tasks_lists", with_db(&ctx, true, lists))
            .title("Task lists")
            .description("List, create, update, delete (confirm true; tasks go to the Inbox unless delete_tasks) or reorder lists. The Inbox cannot be changed.")
            .aliases(&["task_lists", "manage_task_lists", "todo_lists"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "create", "update", "delete", "reorder"], "default": "list" },
                    "list": { "type": "string", "description": "List name or id (update, delete)." },
                    "name": { "type": "string", "description": "New list's name (create)." },
                    "new_name": { "type": "string" },
                    "color": { "type": "string", "enum": ["", "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink", "gray"] },
                    "icon": { "type": "string", "description": "Icon name such as ui/star, ui/home, ui/car." },
                    "delete_tasks": { "type": "boolean" },
                    "confirm": { "type": "boolean" },
                    "order": { "type": "array", "items": { "type": "string" }, "description": "List names or ids (reorder)." }
                }
            }))
            .destructive(),
    ]
}

fn s(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v.param_str(k)).map(|x| x.trim().to_string()).filter(|x| !x.is_empty())
}

/// The task a call is about: `task_id` (an id or a title).
fn target(db: &Db, v: &Value, keys: &[&str]) -> Result<String, AppError> {
    let r = s(v, keys).ok_or_else(|| AppError::BadRequest("task_id required (the id from tasks_list, or the exact title)".into()))?;
    store::resolve_task(db, USER, &r)?.ok_or_else(|| AppError::NotFound(format!("no task matches \"{r}\"; call tasks_list to find its task_id")))
}

/// A refusal LiteAura answered with an error outcome: the call fails with its text.
fn refuse(msg: &str) -> ToolError {
    ToolError::new(msg)
}

fn add(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let now = now_local();
    if let Some(items) = v.get("tasks").and_then(|t| t.as_array()) {
        let mut out = Vec::new();
        for item in items {
            let own = match item {
                Value::String(s) => json!({ "title": s }),
                other => other.clone(),
            };
            // Shared fields (a list, a due date) apply to every item.
            let mut item = v.clone();
            if let (Some(m), Some(o)) = (item.as_object_mut(), own.as_object()) {
                m.remove("tasks");
                for (k, val) in o {
                    m.insert(k.clone(), val.clone());
                }
            }
            let input = TaskInput::from_json(&item, db, USER, now)?;
            out.push(store::create_task(db, USER, &input, now)?.to_json(now));
        }
        return Ok(json!({ "tasks": out, "count": out.len() }));
    }
    let input = TaskInput::from_json(v, db, USER, now)?;
    if input.title.is_none() {
        return Err(AppError::BadRequest("title required".into()).into());
    }
    Ok(store::create_task(db, USER, &input, now)?.to_json(now))
}

fn list(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let now = now_local();
    let list_id = match s(v, &["list", "list_id", "list_name"]) {
        Some(l) => Some(store::resolve_list(db, USER, &l)?.ok_or_else(|| AppError::NotFound(format!("no list named \"{l}\"; tasks_lists shows the lists")))?),
        None => None,
    };
    let date = |k: &[&str]| -> Result<Option<String>, AppError> {
        match s(v, k) {
            Some(d) => Ok(Some(when_from(&d, now)?.0)),
            None => Ok(None),
        }
    };
    let (mut from, mut to) = (date(&["from", "start"])?, date(&["to", "end"])?);
    if let Some(d) = date(&["date", "day"])? {
        from = Some(d.clone());
        to = Some(d);
    }
    let ranged = from.is_some() || to.is_some();
    let mut view = s(v, &["view", "filter"]).unwrap_or_default().to_lowercase();
    if view.is_empty() && !ranged {
        view = "all".into();
    }
    let f = Filter {
        view,
        list_id,
        from,
        to,
        query: s(v, &["query", "q", "search"]),
        include_completed: v.param_bool("include_completed").unwrap_or(ranged),
        limit: v.param_u32("limit").map(|n| n as i64).unwrap_or(100).clamp(1, 500),
    };
    let tasks: Vec<Value> = store::query_tasks(db, USER, &f, now)?.iter().map(|t| t.to_json(now)).collect();
    Ok(json!({ "tasks": tasks, "count": tasks.len(), "today": fmt_date(now.date()) }))
}

fn complete(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let now = now_local();
    let done = !v.param_bool("undo").unwrap_or(false) && v.param_bool("done").unwrap_or(true);
    if let Some(ids) = v.get("task_ids").and_then(|t| t.as_array()) {
        let mut out = Vec::new();
        for r in ids.iter().filter_map(|x| x.as_str()) {
            let id = target(db, &json!({ "task_id": r }), &["task_id"])?;
            let (task, next) = store::set_completed(db, USER, &id, done, now)?;
            out.push(json!({ "task": task.to_json(now), "next": next.map(|n| n.to_json(now)) }));
        }
        return Ok(json!({ "results": out, "count": out.len() }));
    }
    let id = target(db, v, &["task_id", "id", "task", "title"])?;
    let (task, next) = store::set_completed(db, USER, &id, done, now)?;
    Ok(json!({ "task": task.to_json(now), "next": next.map(|n| n.to_json(now)) }))
}

fn str_array(v: &Value, key: &str) -> Vec<String> {
    match v.get(key) {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
        _ => Vec::new(),
    }
}

fn update(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let now = now_local();
    let id = target(db, v, &["task_id", "id", "task"])?;
    let mut params = v.clone();
    if let Some(o) = params.as_object_mut() {
        // `task` names the target here, not the new title.
        o.remove("task");
    }
    let mut input = TaskInput::from_json(&params, db, USER, now)?;
    let add = str_array(v, "add_subtasks");
    let check = str_array(v, "check_subtasks");
    let uncheck = str_array(v, "uncheck_subtasks");
    if !add.is_empty() || !check.is_empty() || !uncheck.is_empty() {
        let cur = store::get_task(db, USER, &id)?.ok_or_else(|| AppError::NotFound("Task not found".into()))?;
        let mut subs: Vec<SubtaskIn> = match input.subtasks.take() {
            Some(s) => s,
            None => cur.subtasks.iter().map(|s| SubtaskIn { id: Some(s.id.clone()), title: s.title.clone(), done: s.done }).collect(),
        };
        let hit = |s: &SubtaskIn, r: &str| s.id.as_deref() == Some(r) || s.title.to_lowercase() == r.to_lowercase();
        for r in &check {
            subs.iter_mut().find(|s| hit(s, r)).ok_or_else(|| AppError::NotFound(format!("no subtask \"{r}\"")))?.done = true;
        }
        for r in &uncheck {
            subs.iter_mut().find(|s| hit(s, r)).ok_or_else(|| AppError::NotFound(format!("no subtask \"{r}\"")))?.done = false;
        }
        subs.extend(add.into_iter().map(|title| SubtaskIn { id: None, title, done: false }));
        input.subtasks = Some(subs);
    }
    let mut task = store::update_task(db, USER, &id, &input, now)?;
    if let Some(m) = v.get("snooze_minutes").and_then(|m| m.as_i64()) {
        task = store::snooze(db, USER, &id, m, now)?;
    }
    if let Some(pos) = v.get("position").and_then(|p| p.as_i64()) {
        let f = Filter { list_id: Some(task.list_id.clone()), ..Default::default() };
        let mut ids: Vec<String> = store::query_tasks(db, USER, &f, now)?.into_iter().map(|t| t.id).filter(|t| t != &id).collect();
        let at = (pos.max(0) as usize).min(ids.len());
        ids.insert(at, id.clone());
        store::reorder(db, USER, &ids, None)?;
        task = store::get_task(db, USER, &id)?.ok_or_else(|| AppError::NotFound("Task not found".into()))?;
    }
    Ok(task.to_json(now))
}

fn delete(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let id = target(db, v, &["task_id", "id", "task", "title"])?;
    if !v.param_bool("confirm").unwrap_or(false) {
        return Err(refuse(
            "refusing: deleting a task is permanent. Use tasks_complete to mark it done; only call tasks_delete \
             with {\"confirm\":true} when the user explicitly asks to delete it.",
        ));
    }
    let task = store::delete_task(db, USER, &id)?;
    Ok(json!({ "task_id": task.id, "title": task.title }))
}

/// Every list with its open count, the view counts and the colours (LiteAura's
/// `routes::lists_payload`).
fn lists_payload(db: &Db) -> Result<Value, AppError> {
    let counts = store::counts(db, USER, now_local())?;
    let lists: Vec<Value> = store::lists(db, USER)?.iter().map(|l| l.to_json(counts["lists"].get(&l.id).and_then(|n| n.as_i64()).unwrap_or(0))).collect();
    Ok(json!({ "lists": lists, "counts": counts, "colors": &store::LIST_COLORS[1..] }))
}

fn lists(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let action = s(v, &["action", "op"]).unwrap_or_else(|| "list".into()).to_lowercase();
    let find = |keys: &[&str]| -> Result<String, AppError> {
        let r = s(v, keys).ok_or_else(|| AppError::BadRequest("list required (a list name or id)".into()))?;
        store::resolve_list(db, USER, &r)?.ok_or_else(|| AppError::NotFound(format!("no list named \"{r}\"")))
    };
    let payload = |action: &str, extra: Value| -> Result<Value, AppError> {
        let mut data = lists_payload(db)?;
        if let (Some(m), Some(e)) = (data.as_object_mut(), extra.as_object()) {
            for (k, val) in e {
                m.insert(k.clone(), val.clone());
            }
            m.insert("action".into(), json!(action));
        }
        Ok(data)
    };
    match action.as_str() {
        "list" | "get" | "show" => Ok(payload("list", json!({}))?),
        "create" | "add" | "new" => {
            let name = s(v, &["name", "list", "title"]).ok_or_else(|| AppError::BadRequest("name required".into()))?;
            let list = store::create_list(db, USER, &name, &s(v, &["color", "colour"]).unwrap_or_default(), &s(v, &["icon"]).unwrap_or_default())?;
            Ok(payload("create", json!({ "list": list.to_json(0) }))?)
        }
        "update" | "rename" | "edit" => {
            let id = find(&["list", "list_id", "name"])?;
            if id == INBOX {
                return Err(AppError::BadRequest("the Inbox is built in and cannot be changed".into()).into());
            }
            let new_name = s(v, &["new_name", "rename_to"]);
            let color = v.param_str("color").or_else(|| v.param_str("colour"));
            let icon = v.param_str("icon");
            let list = store::update_list(db, USER, &id, new_name.as_deref(), color.as_deref(), icon.as_deref())?;
            Ok(payload("update", json!({ "list": list.to_json(0) }))?)
        }
        "delete" | "remove" => {
            let id = find(&["list", "list_id", "name"])?;
            if !v.param_bool("confirm").unwrap_or(false) {
                return Err(refuse("refusing: deleting a list needs {\"confirm\":true}, and only when the user asked for it."));
            }
            let delete_tasks = v.param_bool("delete_tasks").unwrap_or(false);
            let (list, n) = store::delete_list(db, USER, &id, delete_tasks)?;
            Ok(payload(
                "delete",
                json!({ "list": list.to_json(0), "tasks_moved_to_inbox": if delete_tasks { 0 } else { n }, "tasks_deleted": if delete_tasks { n } else { 0 } }),
            )?)
        }
        "reorder" | "sort" => {
            let order = str_array(v, "order");
            let mut ids = Vec::new();
            for r in &order {
                ids.push(store::resolve_list(db, USER, r)?.ok_or_else(|| AppError::NotFound(format!("no list named \"{r}\"")))?);
            }
            store::reorder_lists(db, USER, &ids)?;
            Ok(payload("reorder", json!({}))?)
        }
        other => Err(AppError::BadRequest(format!("unknown action \"{other}\": use list, create, update, delete or reorder")).into()),
    }
}
