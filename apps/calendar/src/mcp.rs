//! `lite-calendar --mcp`: the Calendar tools for AI clients, over MCP on stdin
//! and stdout (docs/mcp.md). Ported from LiteAura's calendar agent tools
//! (`plugins/calendar/src/tools`): same names, parameters and results, through
//! the same core on the window's `calendar.db`. After a change the window and
//! the widgets read the data again and plan their reminders; when neither is
//! running and a reminder is ahead, the app is started windowless (`remind`)
//! so it fires. CalDAV runs on a small runtime of its own, like the window's
//! sync thread.

use std::cell::OnceCell;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use lite_calendar_core::date::{add_days, current_month, month_bounds, normalize_date};
use lite_calendar_core::store::{self, Patch, RangeQuery, Scope};
use lite_calendar_core::{caldav, ics, reminders, transfer, MIGRATIONS};
use lite_compat::{AppError, Db};
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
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
        let dir = lite_core::paths::data_dir("calendar");
        let _ = std::fs::create_dir_all(&dir);
        // CalDAV passwords are encrypted with the key kept next to the database.
        if std::env::var_os("SHINY_CALENDAR_KEY_FILE").is_none() {
            std::env::set_var("SHINY_CALENDAR_KEY_FILE", dir.join("calendar.key"));
        }
        let path = dir.join("calendar.db");
        let db = Db::open_file(&path).map_err(|e| ToolError::new(format!("cannot open {}: {e}", path.display())))?;
        if let Err(e) = db.migrate(MIGRATIONS) {
            eprintln!("{APP}: migrations: {e}");
        }
        Ok(self.db.get_or_init(|| db))
    }
}

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Calendar");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// The data changed: the window and the widgets read it again and plan their
/// reminders. With neither running, a reminder ahead starts the app windowless.
fn changed(db: &Db) {
    let app = lite_core::bus::send(APP, "refresh");
    let widgets = lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
    if app || widgets || std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return;
    }
    let now = chrono::Utc::now().timestamp();
    if reminders::next_fire(db, now, 35).ok().flatten().is_some() {
        lite_core::bus::send_or_start(APP, "remind");
    }
}

/// Wraps a handler that needs the database; `writes` tells the window after a success.
fn with_db(ctx: &Rc<Ctx>, writes: bool, f: fn(&Db, &Value) -> Result<Value, ToolError>) -> impl Fn(&Value) -> Result<Value, ToolError> {
    let ctx = ctx.clone();
    move |a| {
        let db = ctx.db()?;
        let out = f(db, a)?;
        if writes {
            changed(db);
        }
        Ok(out)
    }
}

fn event_fields() -> Value {
    json!({
        "title": { "type": "string" },
        "date": { "type": "string", "description": "Start date: YYYY-MM-DD, today, tomorrow." },
        "end_date": { "type": "string", "description": "Last day of a multi-day event." },
        "start_time": { "type": "string", "description": "HH:MM (24-hour) or 9:30am." },
        "end_time": { "type": "string", "description": "Before the start time: ends the next day." },
        "all_day": { "type": "boolean" },
        "recurrence": {
            "type": ["object", "string", "null"],
            "description": "{freq: daily|weekly|monthly|yearly, interval?, byday?: [\"MO\",\"-1FR\"], bymonthday?, until?: date | count?} or an RRULE string; null stops repeating."
        },
        "reminders": {
            "type": "array",
            "items": { "type": ["integer", "string"] },
            "description": "Minutes before, or \"1h\", \"1d\"; [] for none. Default 10 when timed."
        },
        "calendar": { "type": "string", "description": "Calendar id or name (default: the default calendar)." },
        "description": { "type": "string" },
        "location": { "type": "string" }
    })
}

fn occurrence_props(p: &mut Value) {
    let m = p.as_object_mut().expect("object");
    m.insert("event_id".into(), json!({ "type": "string" }));
    m.insert("occurrence_date".into(), json!({ "type": "string", "format": "date", "description": "The occurrence of a series, from calendar_list." }));
    m.insert("scope".into(), json!({ "type": "string", "enum": ["this", "following", "all"], "default": "all", "description": "Which occurrences of a series." }));
}

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx::default());
    let mut update_props = event_fields();
    occurrence_props(&mut update_props);
    let mut delete_props = json!({ "confirm": { "type": "boolean" } });
    occurrence_props(&mut delete_props);
    let range = json!({
        "month": { "type": "string", "description": "YYYY-MM (default: this month)." },
        "from": { "type": "string", "description": "Alone: 30 days from it." },
        "to": { "type": "string" },
        "date": { "type": "string", "description": "One day." },
        "calendar": { "type": "string", "description": "Calendar id or name." },
        "query": { "type": "string" },
        "include_hidden": { "type": "boolean" },
        "limit": { "type": "integer", "minimum": 1, "maximum": 1000, "default": 300 }
    });
    vec![
        Tool::new("calendar_create", with_db(&ctx, true, create))
            .title("Schedule event")
            .description("Schedule an event; returns it with event_id.")
            .aliases(&["create_event", "add_event", "schedule", "new_event"])
            .schema(json!({ "type": "object", "properties": event_fields(), "required": ["title", "date"] })),
        Tool::new("calendar_list", with_db(&ctx, false, list))
            .title("List events")
            .description("Events in a period, recurring ones expanded into occurrences (each with event_id and occurrence_date).")
            .aliases(&["list_events", "events", "get_events", "calendar"])
            .schema(json!({ "type": "object", "properties": range }))
            .read_only(),
        Tool::new("calendar_get", with_db(&ctx, false, get))
            .title("Day or event")
            .description("One day's events (date), or one event's stored record (event_id): a series shows rrule, exdates and overrides.")
            .aliases(&["get_day", "events_on", "day_events", "calendar_day"])
            .schema(json!({ "type": "object", "properties": { "date": { "type": "string" }, "event_id": { "type": "string" } } }))
            .read_only(),
        Tool::new("calendar_update", with_db(&ctx, true, update))
            .title("Update event")
            .description("Change an event; only the fields passed change. For a series, scope all moves every occurrence by the same days.")
            .aliases(&["update_event", "edit_event", "reschedule", "move_event"])
            .schema(json!({ "type": "object", "properties": update_props, "required": ["event_id"] })),
        Tool::new("calendar_delete", with_db(&ctx, true, delete))
            .title("Delete event")
            .description("Remove an event, or some occurrences of a series; needs confirm true.")
            .aliases(&["delete_event", "remove_event", "cancel_event"])
            .schema(json!({ "type": "object", "properties": delete_props, "required": ["event_id"] }))
            .destructive(),
        Tool::new("calendar_calendars", with_db(&ctx, false, calendars))
            .title("Calendars")
            .description("List calendars and CalDAV accounts.")
            .aliases(&["list_calendars", "calendars"])
            .read_only(),
        Tool::new("calendar_calendar_create", with_db(&ctx, true, calendar_create))
            .title("New calendar")
            .description("Create a calendar.")
            .aliases(&["create_calendar", "new_calendar", "add_calendar"])
            .schema(json!({
                "type": "object",
                "properties": { "name": { "type": "string" }, "color": { "type": "string", "description": "#RRGGBB." } },
                "required": ["name"]
            })),
        Tool::new("calendar_calendar_update", with_db(&ctx, true, calendar_update))
            .title("Update calendar")
            .description("Rename, recolour, hide or show a calendar. Hidden calendars leave the views and fire no reminders.")
            .aliases(&["update_calendar", "rename_calendar", "recolor_calendar", "hide_calendar", "show_calendar"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "calendar": { "type": "string", "description": "Calendar id or name." },
                    "new_name": { "type": "string" },
                    "color": { "type": "string", "description": "#RRGGBB." },
                    "hidden": { "type": "boolean" }
                },
                "required": ["calendar"]
            }))
            .idempotent(),
        Tool::new("calendar_calendar_delete", with_db(&ctx, true, calendar_delete))
            .title("Delete calendar")
            .description("Delete a calendar with all its events; needs confirm true. The default calendar cannot be deleted.")
            .aliases(&["delete_calendar", "remove_calendar"])
            .schema(json!({
                "type": "object",
                "properties": { "calendar": { "type": "string", "description": "Calendar id or name." }, "confirm": { "type": "boolean" } },
                "required": ["calendar"]
            }))
            .destructive(),
        Tool::new("calendar_import", with_db(&ctx, true, import))
            .title("Import iCalendar")
            .description("Import an .ics file from the home folder (path) or ICS text (ics). Events with a known UID are updated, not duplicated.")
            .aliases(&["import_ics", "import_calendar"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative to the home folder, e.g. Downloads/team.ics." },
                    "ics": { "type": "string", "description": "BEGIN:VCALENDAR... text." },
                    "calendar": { "type": "string", "description": "Calendar id or name." }
                }
            })),
        Tool::new("calendar_export", with_db(&ctx, false, export))
            .title("Export iCalendar")
            .description("Save one event (its whole series) or a calendar (default: the default one) as an .ics file in the home folder.")
            .aliases(&["export_ics", "export_calendar", "export_event"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "event_id": { "type": "string" },
                    "calendar": { "type": "string", "description": "Calendar id or name." },
                    "path": { "type": "string", "description": "Relative to the home folder (default Documents/<name>.ics)." }
                }
            }))
            .idempotent(),
        Tool::new("calendar_account_add", with_db(&ctx, true, account_add))
            .title("Connect CalDAV account")
            .description("Connect a CalDAV account (Nextcloud, iCloud app password, Fastmail, Radicale): discovers its calendars and syncs; stores nothing when the server refuses.")
            .aliases(&["add_caldav", "caldav_add", "add_calendar_account"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string" },
                    "username": { "type": "string" },
                    "password": { "type": "string" },
                    "name": { "type": "string" },
                    "sync_minutes": { "type": "integer", "minimum": 5, "maximum": 1440, "default": 15 }
                },
                "required": ["url", "username", "password"]
            }))
            .open_world(),
        Tool::new("calendar_account_update", with_db(&ctx, true, account_update))
            .title("Update CalDAV account")
            .description("Change a CalDAV account's name, password or sync interval.")
            .aliases(&["update_caldav", "caldav_update"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "account": { "type": "string", "description": "Account id or name." },
                    "name": { "type": "string" },
                    "password": { "type": "string" },
                    "sync_minutes": { "type": "integer", "minimum": 5, "maximum": 1440 }
                },
                "required": ["account"]
            }))
            .idempotent(),
        Tool::new("calendar_account_remove", with_db(&ctx, true, account_remove))
            .title("Remove CalDAV account")
            .description("Disconnect a CalDAV account; its calendars leave this device (the server keeps them). Needs confirm true.")
            .aliases(&["remove_caldav", "caldav_remove", "disconnect_calendar_account"])
            .schema(json!({
                "type": "object",
                "properties": { "account": { "type": "string", "description": "Account id or name." }, "confirm": { "type": "boolean" } },
                "required": ["account"]
            }))
            .destructive(),
        Tool::new("calendar_sync", with_db(&ctx, true, sync))
            .title("Sync calendars")
            .description("Sync CalDAV accounts now (default: all); returns pushed, pulled, removed and errors per account.")
            .aliases(&["sync_calendar", "caldav_sync"])
            .schema(json!({ "type": "object", "properties": { "account": { "type": "string", "description": "Account id or name." } } }))
            .open_world(),
    ]
}

fn bad(msg: String) -> ToolError {
    AppError::BadRequest(msg).into()
}

fn event_param(v: &Value) -> Option<String> {
    ["event_id", "id", "series_id"].iter().find_map(|k| v.param_str(k))
}

fn calendar_param(v: &Value) -> Option<String> {
    ["calendar_id", "calendar", "name"].iter().find_map(|k| v.param_str(k))
}

fn patch(v: &Value) -> Result<Patch, ToolError> {
    Patch::from_json(v).map_err(bad)
}

/// A refusal LiteAura answered with an error outcome: the call fails with its text.
fn needs_confirm(v: &Value, action: &str, what: &str) -> Result<(), ToolError> {
    if v.param_bool("confirm").unwrap_or(false) {
        return Ok(());
    }
    Err(ToolError::new(format!("refusing: {what} is permanent. Only call {action} with {{\"confirm\":true}} when the user explicitly asks for it.")))
}

/// The date range a listing was given: `date`, `from`+`to`, or `month`
/// (default: the current month).
fn range_param(v: &Value) -> Result<(String, String), ToolError> {
    if let Some(d) = v.param_str("date").or_else(|| v.param_str("day")) {
        let d = normalize_date(&d).map_err(bad)?;
        return Ok((d.clone(), d));
    }
    match (v.param_str("from"), v.param_str("to")) {
        (Some(f), Some(t)) => Ok((normalize_date(&f).map_err(bad)?, normalize_date(&t).map_err(bad)?)),
        (Some(f), None) => {
            let f = normalize_date(&f).map_err(bad)?;
            let t = add_days(&f, 30).unwrap_or_else(|| f.clone());
            Ok((f, t))
        }
        _ => {
            let month = v.param_str("month").unwrap_or_else(current_month);
            month_bounds(&month).map_err(bad)
        }
    }
}

/// The user's home folder (LiteAura's `os_home`: in Lite, always `$HOME`).
fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// A home-relative path ("Documents/x.ics", "~/x.ics"); anything leaving the
/// home is refused.
fn home_path(raw: &str) -> Result<PathBuf, ToolError> {
    let home = home_dir();
    let t = raw.trim();
    let rel = t.strip_prefix("~/").unwrap_or(t);
    let p = Path::new(rel);
    let joined = if p.is_absolute() {
        p.strip_prefix(&home).map(|r| home.join(r)).map_err(|_| bad("the path must be inside your home folder".into()))?
    } else {
        home.join(p)
    };
    let rest = joined.strip_prefix(&home).map_err(|_| bad("invalid path".into()))?;
    if rest.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_))) {
        return Err(bad("the path must stay inside your home folder".into()));
    }
    Ok(joined)
}

fn display_path(p: &Path) -> String {
    p.strip_prefix(home_dir()).map(|r| r.display().to_string()).unwrap_or_else(|_| p.display().to_string())
}

/* ── Events ──────────────────────────────────────────────────── */

fn create(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let p = patch(v)?;
    if p.date.is_none() {
        return Err(bad("date required: use YYYY-MM-DD (or \"today\"/\"tomorrow\")".into()));
    }
    Ok(store::create_event(db, USER, &p)?.to_json())
}

fn list(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let (from, to) = range_param(v)?;
    let calendars = match v.param_str("calendar").or_else(|| v.param_str("calendar_id")) {
        Some(c) => vec![store::resolve_calendar(db, USER, &c)?.id],
        None => Vec::new(),
    };
    let q = RangeQuery {
        from: from.clone(),
        to: to.clone(),
        calendars,
        include_hidden: v.param_bool("include_hidden").unwrap_or(false),
        limit: v.param_u32("limit").unwrap_or(300).clamp(1, 1000) as usize,
        search: v.param_str("query").or_else(|| v.param_str("q")).or_else(|| v.param_str("search")),
    };
    let occ = store::occurrences(db, USER, &q)?;
    let events = store::occurrences_json(db, USER, &occ)?;
    Ok(json!({ "events": events, "count": events.len(), "from": from, "to": to }))
}

fn get(db: &Db, v: &Value) -> Result<Value, ToolError> {
    if v.param_str("date").is_none() {
        if let Some(id) = event_param(v) {
            let ev = store::resolve_event(db, USER, &id)?;
            let mut out = ev.to_json();
            out["overrides"] = json!(store::overrides_of(db, &ev.id)?.iter().map(|o| o.to_json()).collect::<Vec<_>>());
            return Ok(out);
        }
    }
    let date = normalize_date(&v.param_str("date").unwrap_or_default()).map_err(bad)?;
    let occ = store::occurrences(db, USER, &RangeQuery { from: date.clone(), to: date.clone(), ..Default::default() })?;
    let events = store::occurrences_json(db, USER, &occ)?;
    Ok(json!({ "date": date, "events": events, "count": events.len() }))
}

fn occurrence(v: &Value) -> Option<String> {
    v.param_str("occurrence_date").or_else(|| v.param_str("occurrence"))
}

fn update(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let ev = store::resolve_event(db, USER, &event_param(v).unwrap_or_default())?;
    let p = patch(v)?;
    let scope = Scope::parse(v.param_str("scope").as_deref())?;
    let occ = occurrence(v);
    Ok(store::update_event(db, USER, &ev.id, occ.as_deref(), scope, &p)?.to_json())
}

fn delete(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let ev = store::resolve_event(db, USER, &event_param(v).unwrap_or_default())?;
    needs_confirm(v, "calendar_delete", "deleting an event")?;
    let scope = Scope::parse(v.param_str("scope").as_deref())?;
    let occ = occurrence(v);
    let d = store::delete_event(db, USER, &ev.id, occ.as_deref(), scope)?;
    let scope = match d.scope {
        Scope::This => "this",
        Scope::Following => "following",
        Scope::All => "all",
    };
    Ok(json!({ "event_id": d.event_id, "title": d.title, "scope": scope, "occurrence_date": d.occurrence_date, "date": d.occurrence_date }))
}

/* ── Calendars ───────────────────────────────────────────────── */

fn calendars(db: &Db, _: &Value) -> Result<Value, ToolError> {
    let calendars: Vec<Value> = store::list_calendars(db, USER)?.iter().map(|c| c.to_json()).collect();
    let accounts: Vec<Value> = caldav::list_accounts(db, USER)?.iter().map(|a| a.to_json()).collect();
    Ok(json!({ "calendars": calendars, "accounts": accounts }))
}

fn calendar_create(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let name = v.param_str("name").or_else(|| v.param_str("title")).unwrap_or_default();
    Ok(store::create_calendar(db, USER, &name, v.param_str("color").as_deref())?.to_json())
}

fn calendar_update(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let key = v.param_str("calendar_id").or_else(|| v.param_str("calendar")).unwrap_or_default();
    let cal = store::update_calendar(
        db,
        USER,
        &key,
        v.param_str("new_name").or_else(|| v.param_str("name")).as_deref(),
        v.param_str("color").as_deref(),
        v.param_bool("hidden"),
    )?;
    Ok(cal.to_json())
}

fn calendar_delete(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let cal = store::resolve_calendar(db, USER, &calendar_param(v).unwrap_or_default())?;
    needs_confirm(v, "calendar_calendar_delete", "deleting a calendar with its events")?;
    let cal = store::delete_calendar(db, USER, &cal.id)?;
    Ok(json!({ "calendar_id": cal.id, "name": cal.name }))
}

/* ── ICS ─────────────────────────────────────────────────────── */

fn import(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let text = match v.param_str("ics").filter(|t| t.contains("BEGIN:")) {
        Some(t) => t,
        None => {
            let raw = v.param_str("path").or_else(|| v.param_str("file")).unwrap_or_default();
            if raw.trim().is_empty() {
                return Err(bad("pass `path` (a .ics file in the home folder) or `ics` text".into()));
            }
            let path = home_path(&raw)?;
            let bytes = std::fs::read(&path).map_err(|e| bad(format!("could not read {}: {e}", display_path(&path))))?;
            String::from_utf8_lossy(&bytes).to_string()
        }
    };
    let cal = v.param_str("calendar").or_else(|| v.param_str("calendar_id"));
    let done = transfer::import_text(db, USER, &text, cal.as_deref())?;
    let name = store::get_calendar(db, USER, &done.calendar_id)?.map(|c| c.name).unwrap_or_default();
    Ok(json!({
        "calendar_id": done.calendar_id,
        "calendar_name": name,
        "created": done.created,
        "updated": done.updated,
        "skipped": done.skipped,
        "source_name": ics::parse(&text).name,
    }))
}

fn export(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let event = event_param(v);
    let cal = v.param_str("calendar").or_else(|| v.param_str("calendar_id"));
    let (filename, text, count) = transfer::export_text(db, USER, event.as_deref(), cal.as_deref())?;
    let raw = v.param_str("path").unwrap_or_else(|| format!("Documents/{filename}"));
    let mut path = home_path(&raw)?;
    if raw.ends_with('/') || path.is_dir() {
        path = path.join(&filename);
    }
    // Whoever wrote the text the assistant read may have chosen the path: only
    // calendar files, and never over one that is there.
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ics")) {
        path.as_mut_os_string().push(".ics");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| AppError::Internal(format!("could not create the folder: {e}")))?;
    }
    let path = lite_mcp::write_new(&path, text.as_bytes()).map_err(|e| AppError::Internal(format!("could not save the file: {e}")))?;
    Ok(json!({ "path": display_path(&path), "count": count, "filename": filename }))
}

/* ── CalDAV ──────────────────────────────────────────────────── */

/// Runs CalDAV's async code to its end on a runtime of its own.
fn block_on<T>(f: impl std::future::Future<Output = T>) -> Result<T, ToolError> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| ToolError::new(format!("runtime: {e}")))?;
    Ok(rt.block_on(f))
}

fn account_add(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let get = |k: &str| v.param_str(k).unwrap_or_default();
    let acc = caldav::add_account(
        db,
        USER,
        &caldav::NewAccount {
            name: &get("name"),
            url: &v.param_str("url").or_else(|| v.param_str("server")).unwrap_or_default(),
            username: &v.param_str("username").or_else(|| v.param_str("user")).unwrap_or_default(),
            password: &get("password"),
            sync_minutes: v.param_u32("sync_minutes").map(|m| m as i64),
        },
    )?;
    match block_on(caldav::sync_account(db, USER, &acc.id))? {
        Ok(report) => {
            let acc = caldav::get_account(db, USER, &acc.id)?;
            Ok(json!({ "account": acc.to_json(), "sync": report.to_json() }))
        }
        Err(e) => {
            let _ = caldav::remove_account(db, USER, &acc.id);
            Err(ToolError::new(format!("could not connect: {e}")))
        }
    }
}

fn account_update(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let key = v.param_str("account_id").or_else(|| v.param_str("account")).unwrap_or_default();
    let acc = caldav::update_account(
        db,
        USER,
        &key,
        v.param_str("name").as_deref(),
        v.param_str("password").as_deref(),
        v.param_u32("sync_minutes").map(|m| m as i64),
    )?;
    Ok(acc.to_json())
}

fn account_remove(db: &Db, v: &Value) -> Result<Value, ToolError> {
    let key = v.param_str("account_id").or_else(|| v.param_str("account")).unwrap_or_default();
    let acc = caldav::get_account(db, USER, &key)?;
    needs_confirm(v, "calendar_account_remove", "removing a calendar account")?;
    let acc = caldav::remove_account(db, USER, &acc.id)?;
    Ok(json!({ "account_id": acc.id, "name": acc.name }))
}

fn sync(db: &Db, v: &Value) -> Result<Value, ToolError> {
    match v.param_str("account_id").or_else(|| v.param_str("account")) {
        Some(key) => {
            let acc = caldav::get_account(db, USER, &key)?;
            let report = block_on(caldav::sync_account(db, USER, &acc.id))??;
            Ok(json!({ "accounts": [{ "account_id": acc.id, "name": acc.name, "result": report.to_json() }], "count": 1 }))
        }
        None => {
            let accounts = caldav::list_accounts(db, USER)?;
            if accounts.is_empty() {
                return Err(ToolError::new("no CalDAV account is connected; add one with calendar_account_add"));
            }
            // LiteAura's `routes::sync_user`: every account, errors per account.
            let mut results = Vec::new();
            for acc in accounts {
                let r = match block_on(caldav::sync_account(db, USER, &acc.id))? {
                    Ok(rep) => json!({ "account_id": acc.id, "name": acc.name, "result": rep.to_json() }),
                    Err(e) => json!({ "account_id": acc.id, "name": acc.name, "error": e.to_string() }),
                };
                results.push(r);
            }
            Ok(json!({ "accounts": results, "count": results.len() }))
        }
    }
}
