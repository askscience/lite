//! `file_bookmarks`: folders the user pinned to the Files sidebar
//! (migration `002_file_bookmarks.sql`). Paths are stored in the API's
//! home-relative form; the caller resolves and checks them first.

use serde::Serialize;
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;

/// Most bookmarks one user keeps.
pub const MAX_BOOKMARKS: usize = 100;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Bookmark {
    pub path: String,
    /// The label shown; the folder's own name when empty.
    pub name: String,
}

/// Create the table on an install whose migration has not run.
pub fn ensure_schema(db: &Db) {
    let _ = db.execute(
        "CREATE TABLE IF NOT EXISTS file_bookmarks (\
             owner TEXT NOT NULL, path TEXT NOT NULL, name TEXT NOT NULL DEFAULT '', \
             position INTEGER NOT NULL DEFAULT 0, \
             created_at TEXT NOT NULL DEFAULT (datetime('now')), \
             PRIMARY KEY (owner, path))",
        &[],
    );
}

fn text(v: &Value) -> String {
    match v {
        Value::Text(s) => s.clone(),
        Value::Int(i) => i.to_string(),
        _ => String::new(),
    }
}

/// The label for a path: its last segment (`Home` for the root).
pub fn default_name(path: &str) -> String {
    path.trim_end_matches('/').rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("Home").to_string()
}

/// A label: trimmed, single-line, at most 80 characters; empty means default.
pub fn clean_label(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect()
}

/// The owner's bookmarks in sidebar order.
pub fn list(db: &Db, owner: &str) -> Result<Vec<Bookmark>, AppError> {
    let rows = db.query(
        "SELECT path, name FROM file_bookmarks WHERE owner = ? ORDER BY position, created_at",
        &[Value::text(owner)],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            let path = r.first().map(text).unwrap_or_default();
            let name = r.get(1).map(text).filter(|n| !n.is_empty()).unwrap_or_else(|| default_name(&path));
            Bookmark { path, name }
        })
        .collect())
}

/// Add (or relabel) a bookmark at the end of the list.
pub fn add(db: &Db, owner: &str, path: &str, name: &str) -> Result<Vec<Bookmark>, AppError> {
    let current = list(db, owner)?;
    let label = clean_label(name);
    if current.iter().any(|b| b.path == path) {
        if !label.is_empty() {
            db.execute(
                "UPDATE file_bookmarks SET name = ? WHERE owner = ? AND path = ?",
                &[Value::text(label), Value::text(owner), Value::text(path)],
            )?;
        }
        return list(db, owner);
    }
    if current.len() >= MAX_BOOKMARKS {
        return Err(AppError::BadRequest(format!("at most {MAX_BOOKMARKS} bookmarks")));
    }
    db.execute(
        "INSERT INTO file_bookmarks (owner, path, name, position) VALUES (?, ?, ?, \
         (SELECT COALESCE(MAX(position), 0) + 1 FROM file_bookmarks WHERE owner = ?))",
        &[Value::text(owner), Value::text(path), Value::text(label), Value::text(owner)],
    )?;
    list(db, owner)
}

/// Remove a bookmark; true when one was there.
pub fn remove(db: &Db, owner: &str, path: &str) -> Result<bool, AppError> {
    Ok(db.execute(
        "DELETE FROM file_bookmarks WHERE owner = ? AND path = ?",
        &[Value::text(owner), Value::text(path)],
    )? > 0)
}

/// Follow a rename or move: bookmarks of `from` and below point at `to`.
pub fn moved(db: &Db, owner: &str, from: &str, to: &str) {
    let Ok(all) = list(db, owner) else { return };
    for b in all {
        let new_path = if b.path == from {
            to.to_string()
        } else if let Some(rest) = b.path.strip_prefix(&format!("{from}/")) {
            format!("{to}/{rest}")
        } else {
            continue;
        };
        let _ = db.execute(
            "UPDATE OR REPLACE file_bookmarks SET path = ? WHERE owner = ? AND path = ?",
            &[Value::text(new_path), Value::text(owner), Value::text(b.path)],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(default_name("Documents/Work"), "Work");
        assert_eq!(default_name(""), "Home");
        assert_eq!(default_name("Music/"), "Music");
        assert_eq!(clean_label("  my \n  folder "), "my folder");
        assert_eq!(clean_label(&"x".repeat(200)).len(), 80);
    }
}
