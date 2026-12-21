//! Database rows the editor keeps per user: recent files, the window's open
//! tabs (with a draft of each unsaved buffer) and files the assistant asked to
//! open while the window was closed.

use serde_json::{json, Value as Json};
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_opt_text, as_text};

/// How many recent files are kept per user.
pub const RECENT_KEEP: i64 = 30;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Remember `path` as recently opened or saved.
pub fn touch_recent(db: &Db, user: &str, path: &str) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO editor_recent (user_id, path, opened_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT(user_id, path) DO UPDATE SET opened_at = excluded.opened_at",
        &[Value::text(user), Value::text(path), Value::Int(now_ms())],
    )?;
    db.execute(
        "DELETE FROM editor_recent WHERE user_id = ?1 AND path NOT IN \
         (SELECT path FROM editor_recent WHERE user_id = ?1 ORDER BY opened_at DESC LIMIT ?2)",
        &[Value::text(user), Value::Int(RECENT_KEEP)],
    )?;
    Ok(())
}

pub fn recent(db: &Db, user: &str, limit: i64) -> Result<Vec<Json>, AppError> {
    let rows = db.query(
        "SELECT path, opened_at FROM editor_recent WHERE user_id = ?1 ORDER BY opened_at DESC LIMIT ?2",
        &[Value::text(user), Value::Int(limit)],
    )?;
    Ok(rows.iter().map(|r| json!({ "path": as_text(&r[0]), "opened_at": as_int(&r[1]) })).collect())
}

pub fn forget_recent(db: &Db, user: &str, path: Option<&str>) -> Result<usize, AppError> {
    match path {
        Some(p) => db.execute(
            "DELETE FROM editor_recent WHERE user_id = ?1 AND path = ?2",
            &[Value::text(user), Value::text(p)],
        ),
        None => db.execute("DELETE FROM editor_recent WHERE user_id = ?1", &[Value::text(user)]),
    }
}

/// Rename a recent entry and any open tab after a save as / move.
pub fn rename_path(db: &Db, user: &str, from: &str, to: &str) -> Result<(), AppError> {
    db.execute(
        "DELETE FROM editor_recent WHERE user_id = ?1 AND path = ?2",
        &[Value::text(user), Value::text(from)],
    )?;
    touch_recent(db, user, to)
}

/// One open tab as the window reports it.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct TabIn {
    pub id: String,
    pub path: Option<String>,
    pub title: Option<String>,
    pub language: Option<String>,
    pub dirty: bool,
    pub base_mtime: Option<i64>,
    pub cursor: Option<i64>,
    pub eol: Option<String>,
    pub encoding: Option<String>,
    /// `Some(Some(text))` sets the draft, `Some(None)` (JSON null) clears it,
    /// absent keeps the stored one while the tab stays dirty.
    #[serde(default, deserialize_with = "deserialize_some")]
    pub draft: Option<Option<String>>,
}

fn deserialize_some<'de, D>(d: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    Option::<String>::deserialize(d).map(Some)
}

/// Largest draft kept for an unsaved buffer.
pub const MAX_DRAFT: usize = 8 * 1024 * 1024;

/// Replace the user's tab list with `tabs`.
pub fn save_session(db: &Db, user: &str, tabs: &[TabIn], active: Option<&str>) -> Result<(), AppError> {
    // A stored draft is read only for a tab that keeps it (a big one is not
    // read back on every save of the session).
    let old_draft = |id: &str| -> Option<String> {
        db.query(
            "SELECT draft FROM editor_tabs WHERE user_id = ?1 AND tab_id = ?2",
            &[Value::text(user), Value::text(id)],
        )
        .ok()
        .and_then(|rows| rows.first().and_then(|r| as_opt_text(&r[0])))
    };
    let now = now_ms();
    let mut rows: Vec<(usize, &TabIn, Option<String>)> = Vec::new();
    for (i, tab) in tabs.iter().enumerate().take(64) {
        if tab.id.trim().is_empty() {
            continue;
        }
        let draft = if !tab.dirty {
            None
        } else {
            match &tab.draft {
                Some(Some(text)) if text.len() <= MAX_DRAFT => Some(text.clone()),
                Some(Some(_)) => old_draft(&tab.id),
                Some(None) => None,
                None => old_draft(&tab.id),
            }
        };
        rows.push((i, tab, draft));
    }
    db.execute("DELETE FROM editor_tabs WHERE user_id = ?1", &[Value::text(user)])?;
    for (i, tab, draft) in rows {
        let opt = |v: &Option<String>| v.as_ref().map(|s| Value::text(s.clone())).unwrap_or(Value::Null);
        db.execute(
            "INSERT INTO editor_tabs (user_id, tab_id, position, path, title, language, dirty, base_mtime, \
             cursor, active, eol, encoding, draft, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            &[
                Value::text(user),
                Value::text(&tab.id),
                Value::Int(i as i64),
                opt(&tab.path),
                opt(&tab.title),
                opt(&tab.language),
                Value::Int(tab.dirty as i64),
                tab.base_mtime.map(Value::Int).unwrap_or(Value::Null),
                tab.cursor.map(Value::Int).unwrap_or(Value::Null),
                Value::Int((Some(tab.id.as_str()) == active) as i64),
                opt(&tab.eol),
                opt(&tab.encoding),
                draft.map(Value::Text).unwrap_or(Value::Null),
                Value::Int(now),
            ],
        )?;
    }
    Ok(())
}

/// The stored tabs, in order. Drafts are included only when `with_drafts`.
pub fn load_session(db: &Db, user: &str, with_drafts: bool) -> Result<Vec<Json>, AppError> {
    let rows = db.query(
        "SELECT tab_id, path, title, language, dirty, base_mtime, cursor, active, eol, encoding, \
         CASE WHEN ?2 THEN draft ELSE NULL END, draft IS NOT NULL \
         FROM editor_tabs WHERE user_id = ?1 ORDER BY position",
        &[Value::text(user), Value::Int(with_drafts as i64)],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            let mut tab = json!({
                "id": as_text(&r[0]),
                "path": as_opt_text(&r[1]),
                "title": as_opt_text(&r[2]),
                "language": as_opt_text(&r[3]),
                "dirty": as_int(&r[4]) != 0,
                "base_mtime": match &r[5] { Value::Int(n) => json!(n), _ => Json::Null },
                "cursor": match &r[6] { Value::Int(n) => json!(n), _ => Json::Null },
                "active": as_int(&r[7]) != 0,
                "eol": as_opt_text(&r[8]),
                "encoding": as_opt_text(&r[9]),
                "has_draft": as_int(&r[11]) != 0,
            });
            if with_drafts {
                tab["draft"] = match &r[10] { Value::Text(t) => Json::String(t.clone()), _ => Json::Null };
            }
            tab
        })
        .collect())
}

/// The draft of an open tab, found by tab id or by path.
pub fn draft_for(db: &Db, user: &str, tab_id: Option<&str>, path: Option<&str>) -> Result<Option<(String, Option<String>)>, AppError> {
    let rows = db.query(
        "SELECT draft, path FROM editor_tabs WHERE user_id = ?1 AND draft IS NOT NULL \
         AND ((?2 IS NOT NULL AND tab_id = ?2) OR (?3 IS NOT NULL AND path = ?3)) LIMIT 1",
        &[
            Value::text(user),
            tab_id.map(Value::text).unwrap_or(Value::Null),
            path.map(Value::text).unwrap_or(Value::Null),
        ],
    )?;
    Ok(rows.first().map(|r| (as_text(&r[0]), as_opt_text(&r[1]))))

}

/// Is `path` open in the window with unsaved changes?
pub fn is_dirty(db: &Db, user: &str, path: &str) -> Result<bool, AppError> {
    let rows = db.query(
        "SELECT 1 FROM editor_tabs WHERE user_id = ?1 AND path = ?2 AND dirty = 1 LIMIT 1",
        &[Value::text(user), Value::text(path)],
    )?;
    Ok(!rows.is_empty())
}

/// Queue a file for the window to open (it drains the queue when it mounts
/// and after every assistant turn).
pub fn queue_open(db: &Db, user: &str, path: &str, line: Option<i64>) -> Result<(), AppError> {
    db.execute(
        "DELETE FROM editor_pending WHERE user_id = ?1 AND path = ?2",
        &[Value::text(user), Value::text(path)],
    )?;
    db.execute(
        "INSERT INTO editor_pending (user_id, path, line, created_at) VALUES (?1, ?2, ?3, ?4)",
        &[Value::text(user), Value::text(path), line.map(Value::Int).unwrap_or(Value::Null), Value::Int(now_ms())],
    )?;
    Ok(())
}

/// Take every queued open (oldest first). Entries older than a day are dropped.
pub fn drain_pending(db: &Db, user: &str) -> Result<Vec<Json>, AppError> {
    let rows = db.query(
        "SELECT path, line FROM editor_pending WHERE user_id = ?1 AND created_at > ?2 ORDER BY id",
        &[Value::text(user), Value::Int(now_ms() - 86_400_000)],
    )?;
    db.execute("DELETE FROM editor_pending WHERE user_id = ?1", &[Value::text(user)])?;
    Ok(rows
        .iter()
        .map(|r| json!({ "path": as_text(&r[0]), "line": match &r[1] { Value::Int(n) => json!(n), _ => Json::Null } }))
        .collect())
}
