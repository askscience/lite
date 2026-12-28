//! Which apps, and what of their tables is the same on a phone and on the computer.

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_text;

use crate::{Row, USER};

pub struct Table {
    pub name: &'static str,
    /// What a person can change.
    pub columns: &'static [&'static str],
    /// Goes along, but is no change by itself. `updated_at` says who was last.
    pub quiet: &'static [&'static str],
    /// Long texts, merged line by line.
    pub texts: &'static [&'static str],
    pub blobs: &'static [&'static str],
    /// The rows a phone offers: not those of an account of its own.
    pub offered: &'static str,
}

pub struct Kind {
    pub app: &'static str,
    pub migrations: &'static [(&'static str, &'static str)],
    pub tables: &'static [Table],
}

const TIMES: &[&str] = &["created_at", "updated_at"];

pub const KINDS: &[Kind] = &[
    Kind {
        app: "tasks",
        migrations: lite_tasks_core::MIGRATIONS,
        tables: &[
            Table { name: "tasks_lists", columns: &["name", "color", "icon", "position"], quiet: TIMES, texts: &[], blobs: &[], offered: "1" },
            Table {
                name: "tasks_items",
                columns: &["list_id", "title", "notes", "due_date", "due_time", "priority", "repeat_unit", "repeat_interval", "remind_at", "completed_at", "spawned_id", "position"],
                quiet: TIMES,
                texts: &["notes"],
                blobs: &[],
                offered: "1",
            },
            Table { name: "tasks_subtasks", columns: &["task_id", "title", "done", "position"], quiet: &[], texts: &[], blobs: &[], offered: "1" },
        ],
    },
    Kind {
        app: "calendar",
        migrations: lite_calendar_core::MIGRATIONS,
        tables: &[
            Table { name: "calendar_calendars", columns: &["name", "color", "hidden", "position", "is_default", "read_only"], quiet: TIMES, texts: &[], blobs: &[], offered: "account_id IS NULL" },
            Table {
                name: "calendar_events",
                columns: &[
                    "calendar_id", "title", "description", "location", "date", "end_date", "start_time", "end_time", "all_day", "rrule", "exdates", "parent_id", "recurrence_id", "reminders", "uid",
                ],
                quiet: &["sequence", "created_at", "updated_at"],
                texts: &["description"],
                blobs: &[],
                offered: "calendar_id NOT IN (SELECT id FROM calendar_calendars WHERE account_id IS NOT NULL)",
            },
        ],
    },
    Kind {
        app: "contacts",
        migrations: lite_contacts_core::MIGRATIONS,
        tables: &[Table {
            name: "contacts_contacts",
            columns: &[
                "uid", "prefix", "given_name", "middle_name", "family_name", "suffix", "nickname", "display_name", "company", "department", "title", "birthday", "notes", "favorite", "emails", "phones",
                "addresses", "urls", "groups_json", "photo",
            ],
            quiet: &["photo_rev", "search_text", "sort_family", "sort_given", "created_at", "updated_at"],
            texts: &["notes"],
            blobs: &["photo"],
            offered: "account_id IS NULL",
        }],
    },
];

fn one(db: &Db, sql: &str, p: &[Value]) -> Result<Option<Vec<Value>>, AppError> {
    Ok(db.query(sql, p)?.into_iter().next())
}

fn there(db: &Db, sql: &str, p: &[Value]) -> Result<bool, AppError> {
    Ok(one(db, sql, p)?.is_some())
}

/// Makes what came fit what is here: nothing may point to a list or a calendar that is gone.
pub fn fit(db: &Db, t: &Table, row: &mut Row) -> Result<(), AppError> {
    let (at, home, whole) = match t.name {
        "tasks_items" => ("list_id", "SELECT 'inbox'", "SELECT 1 FROM tasks_lists WHERE id = ?1"),
        "calendar_events" => ("calendar_id", "SELECT id FROM calendar_calendars WHERE is_default = 1", "SELECT 1 FROM calendar_calendars WHERE id = ?1"),
        _ => return Ok(()),
    };
    let i = t.columns.iter().position(|c| *c == at).unwrap_or(0);
    let now = row.v[i].as_str().unwrap_or("").to_string();
    if !there(db, whole, &[Value::text(now)])? {
        if let Some(r) = one(db, home, &[])? {
            row.v[i] = as_text(&r[0]).into();
        }
    }
    Ok(())
}

/// Whether the computer keeps its own whatever the phone says.
pub fn refuses(db: &Db, t: &Table, id: &str, theirs: Option<&Row>) -> Result<bool, AppError> {
    match t.name {
        // Each begins with a default calendar of its own: the computer's stays.
        "calendar_calendars" => {
            let default = theirs.is_some_and(|r| r.v[4] == 1);
            Ok((default && !there(db, "SELECT 1 FROM calendar_calendars WHERE id = ?1", &[Value::text(id)])? && there(db, "SELECT 1 FROM calendar_calendars WHERE is_default = 1", &[])?)
                // A calendar of a server is taken away on the computer, with its account.
                || (theirs.is_none() && there(db, "SELECT 1 FROM calendar_calendars WHERE id = ?1 AND (account_id IS NOT NULL OR is_default = 1)", &[Value::text(id)])?))
        }
        "calendar_events" => there(db, "SELECT 1 FROM calendar_events e JOIN calendar_calendars c ON c.id = e.calendar_id WHERE e.id = ?1 AND c.read_only = 1", &[Value::text(id)]),
        _ => Ok(false),
    }
}

/// After a row was written: a server that has it too must hear of the change.
pub fn written(db: &Db, t: &Table, id: &str) -> Result<(), AppError> {
    let sql = match t.name {
        "calendar_events" => "UPDATE calendar_events SET dirty = 1 WHERE id = ?1 AND calendar_id IN (SELECT id FROM calendar_calendars WHERE account_id IS NOT NULL)",
        "contacts_contacts" => "UPDATE contacts_contacts SET dirty = 1 WHERE id = ?1 AND account_id IS NOT NULL",
        _ => return Ok(()),
    };
    db.execute(sql, &[Value::text(id)]).map(|_| ())
}

/// Before a row is deleted: a server that has it too must delete it.
pub fn leaving(db: &Db, t: &Table, id: &str) -> Result<(), AppError> {
    let id = &[Value::text(id)];
    match t.name {
        "calendar_events" => {
            // The rows of a series are one thing there: while one is left the thing only changes.
            const REST: &str = "FROM calendar_events o, calendar_events e WHERE e.id = ?1 AND o.id <> e.id AND o.calendar_id = e.calendar_id AND o.uid = e.uid";
            if there(db, &format!("SELECT 1 {REST}"), id)? {
                db.execute(&format!("UPDATE calendar_events SET dirty = 1 WHERE href <> '' AND id IN (SELECT o.id {REST})"), id)?;
            } else {
                db.execute("INSERT OR REPLACE INTO calendar_tombstones (calendar_id, href, etag) SELECT calendar_id, href, etag FROM calendar_events WHERE id = ?1 AND href <> ''", id)?;
            }
        }
        "contacts_contacts" => {
            db.execute(
                "INSERT OR REPLACE INTO contacts_tombstones (account_id, user_id, href, etag) SELECT account_id, user_id, remote_href, COALESCE(remote_etag, '') FROM contacts_contacts \
                 WHERE id = ?1 AND COALESCE(account_id, '') <> '' AND COALESCE(remote_href, '') <> ''",
                id,
            )?;
        }
        _ => {}
    }
    Ok(())
}

/// On the phone, the first time: the computer's default calendar takes the place of its own.
pub fn first_default(db: &Db, t: &Table, id: &str, row: &Row) -> Result<(), AppError> {
    if t.name != "calendar_calendars" || row.v[4] != 1 {
        return Ok(());
    }
    let p = &[Value::text(id), Value::text(USER)];
    const OLD: &str = "SELECT id FROM calendar_calendars WHERE is_default = 1 AND id <> ?1 AND user_id = ?2 AND account_id IS NULL";
    db.execute(&format!("UPDATE calendar_events SET calendar_id = ?1 WHERE calendar_id IN ({OLD})"), p)?;
    db.execute(&format!("DELETE FROM calendar_calendars WHERE id IN ({OLD})"), p).map(|_| ())
}
