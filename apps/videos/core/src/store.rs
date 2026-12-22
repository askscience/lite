//! Lists: the one "Watch later" list every user has (`kind = 'later'`, made
//! the first time it is used) and the lists they name themselves. A list
//! holds video ids in order (`videos_list_items.position`, kept dense by
//! [`compact`]); a video can be in several lists and twice in one.

use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};

use crate::library::{self, Item};

/// Items a list holds at most.
pub const MAX_ITEMS: usize = 2000;

/// The id of the user's "Watch later" list, made on first use.
pub fn later_id(db: &Db, uid: &str) -> Result<String, AppError> {
    let rows = db.query(
        "SELECT id FROM videos_lists WHERE user_id = ?1 AND kind = 'later' LIMIT 1",
        &[Value::text(uid)],
    )?;
    if let Some(r) = rows.first() {
        return Ok(as_text(&r[0]));
    }
    let id = uuid::Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO videos_lists (id, user_id, name, kind) VALUES (?1, ?2, 'Watch later', 'later')",
        &[Value::text(&id), Value::text(uid)],
    )?;
    Ok(id)
}

fn owns(db: &Db, uid: &str, id: &str) -> Result<bool, AppError> {
    Ok(!db
        .query("SELECT 1 FROM videos_lists WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id)])?
        .is_empty())
}

fn require(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    if owns(db, uid, id)? {
        Ok(())
    } else {
        Err(AppError::NotFound("list not found".into()))
    }
}

/// Every list with its size and the first video (its thumbnail stands for
/// the list); "Watch later" first.
pub fn lists(db: &Db, uid: &str) -> Result<Json, AppError> {
    later_id(db, uid)?;
    let rows = db.query(
        "SELECT l.id, l.name, l.kind, COUNT(i.video_id), l.updated_at FROM videos_lists l \
         LEFT JOIN videos_list_items i ON i.list_id = l.id WHERE l.user_id = ?1 \
         GROUP BY l.id ORDER BY CASE WHEN l.kind = 'later' THEN 0 ELSE 1 END, l.name COLLATE NOCASE",
        &[Value::text(uid)],
    )?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let id = as_text(&r[0]);
        let first = db.query(
            "SELECT video_id FROM videos_list_items WHERE list_id = ?1 ORDER BY position LIMIT 1",
            &[Value::text(&id)],
        )?;
        let thumb = match first.first() {
            Some(f) => library::item(db, uid, &as_text(&f[0]))?.map(|it| thumb_of(&it)),
            None => None,
        };
        out.push(json!({
            "id": id,
            "name": as_text(&r[1]),
            "kind": as_text(&r[2]),
            "videos": as_int(&r[3]),
            "updated_at": as_text(&r[4]),
            "thumb_url": thumb,
        }));
    }
    Ok(Json::Array(out))
}

fn thumb_of(it: &Item) -> String {
    if it.is_stream() {
        crate::discover::safe_https(&it.artwork_url).unwrap_or_default()
    } else {
        format!("/api/videos/thumb/{}?v={}", it.id, it.mtime)
    }
}

/// A list's name and kind.
pub fn info(db: &Db, uid: &str, id: &str) -> Result<(String, String), AppError> {
    let rows = db.query(
        "SELECT name, kind FROM videos_lists WHERE user_id = ?1 AND id = ?2",
        &[Value::text(uid), Value::text(id)],
    )?;
    let r = rows.first().ok_or_else(|| AppError::NotFound("list not found".into()))?;
    Ok((as_text(&r[0]), as_text(&r[1])))
}

/// A list's videos in order.
pub fn items(db: &Db, uid: &str, id: &str) -> Result<Vec<Item>, AppError> {
    require(db, uid, id)?;
    let rows = db.query(
        "SELECT video_id FROM videos_list_items WHERE list_id = ?1 ORDER BY position",
        &[Value::text(id)],
    )?;
    let ids: Vec<String> = rows.iter().map(|r| as_text(&r[0])).collect();
    library::by_ids(db, uid, &ids)
}

pub fn create(db: &Db, uid: &str, name: &str) -> Result<String, AppError> {
    let name: String = name.trim().chars().take(120).collect();
    if name.is_empty() {
        return Err(AppError::BadRequest("a list needs a name".into()));
    }
    let id = uuid::Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO videos_lists (id, user_id, name, kind) VALUES (?1, ?2, ?3, 'user')",
        &[Value::text(&id), Value::text(uid), Value::text(&name)],
    )?;
    crate::search::list_changed(db, uid, &id);
    Ok(id)
}

pub fn rename(db: &Db, uid: &str, id: &str, name: &str) -> Result<(), AppError> {
    require(db, uid, id)?;
    let name: String = name.trim().chars().take(120).collect();
    if name.is_empty() {
        return Err(AppError::BadRequest("a list needs a name".into()));
    }
    db.execute(
        "UPDATE videos_lists SET name = ?3, updated_at = datetime('now') WHERE user_id = ?1 AND id = ?2 AND kind = 'user'",
        &[Value::text(uid), Value::text(id), Value::text(&name)],
    )?;
    crate::search::list_changed(db, uid, id);
    Ok(())
}

/// Delete one of the user's own lists ("Watch later" stays, it is emptied).
pub fn delete(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    let (_, kind) = info(db, uid, id)?;
    db.execute("DELETE FROM videos_list_items WHERE list_id = ?1", &[Value::text(id)])?;
    if kind == "later" {
        crate::search::list_changed(db, uid, id);
        return Ok(());
    }
    db.execute("DELETE FROM videos_lists WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id)])?;
    crate::search::list_gone(uid, id);
    Ok(())
}

fn touch(db: &Db, id: &str) -> Result<(), AppError> {
    db.execute("UPDATE videos_lists SET updated_at = datetime('now') WHERE id = ?1", &[Value::text(id)])?;
    Ok(())
}

/// Append videos (ids the user has) to a list; returns how many went in.
pub fn add(db: &Db, uid: &str, id: &str, video_ids: &[String]) -> Result<usize, AppError> {
    require(db, uid, id)?;
    let rows = db.query(
        "SELECT COALESCE(MAX(position), -1), COUNT(*) FROM videos_list_items WHERE list_id = ?1",
        &[Value::text(id)],
    )?;
    let (mut pos, count) = rows.first().map(|r| (as_int(&r[0]), as_int(&r[1]) as usize)).unwrap_or((-1, 0));
    let room = MAX_ITEMS.saturating_sub(count);
    let mut added = 0;
    for vid in video_ids.iter().take(room) {
        if library::item(db, uid, vid)?.is_none() {
            continue;
        }
        pos += 1;
        db.execute(
            "INSERT INTO videos_list_items (list_id, position, video_id) VALUES (?1, ?2, ?3)",
            &[Value::text(id), Value::Int(pos), Value::text(vid)],
        )?;
        added += 1;
    }
    touch(db, id)?;
    crate::search::list_changed(db, uid, id);
    Ok(added)
}

/// Remove the items at these positions.
pub fn remove(db: &Db, uid: &str, id: &str, positions: &[i64]) -> Result<(), AppError> {
    require(db, uid, id)?;
    for p in positions {
        db.execute("DELETE FROM videos_list_items WHERE list_id = ?1 AND position = ?2", &[Value::text(id), Value::Int(*p)])?;
    }
    compact(db, id)?;
    touch(db, id)?;
    crate::search::list_changed(db, uid, id);
    Ok(())
}

/// Remove a video from a list wherever it is (Watch later once it is seen).
pub fn remove_video(db: &Db, uid: &str, id: &str, video_id: &str) -> Result<(), AppError> {
    require(db, uid, id)?;
    db.execute("DELETE FROM videos_list_items WHERE list_id = ?1 AND video_id = ?2", &[Value::text(id), Value::text(video_id)])?;
    compact(db, id)?;
    crate::search::list_changed(db, uid, id);
    Ok(())
}

/// Move the item at `from` to `to`.
pub fn reorder(db: &Db, uid: &str, id: &str, from: i64, to: i64) -> Result<(), AppError> {
    require(db, uid, id)?;
    let rows = db.query("SELECT video_id FROM videos_list_items WHERE list_id = ?1 ORDER BY position", &[Value::text(id)])?;
    let mut ids: Vec<String> = rows.iter().map(|r| as_text(&r[0])).collect();
    let (from, to) = (from.max(0) as usize, to.max(0) as usize);
    if from >= ids.len() {
        return Ok(());
    }
    let v = ids.remove(from);
    ids.insert(to.min(ids.len()), v);
    write_all(db, id, &ids)?;
    crate::search::list_changed(db, uid, id);
    Ok(())
}

fn write_all(db: &Db, id: &str, ids: &[String]) -> Result<(), AppError> {
    db.execute("DELETE FROM videos_list_items WHERE list_id = ?1", &[Value::text(id)])?;
    for (i, v) in ids.iter().enumerate() {
        db.execute(
            "INSERT INTO videos_list_items (list_id, position, video_id) VALUES (?1, ?2, ?3)",
            &[Value::text(id), Value::Int(i as i64), Value::text(v)],
        )?;
    }
    Ok(())
}

/// Positions 0..n again after removals.
pub fn compact(db: &Db, id: &str) -> Result<(), AppError> {
    let rows = db.query("SELECT video_id FROM videos_list_items WHERE list_id = ?1 ORDER BY position", &[Value::text(id)])?;
    let ids: Vec<String> = rows.iter().map(|r| as_text(&r[0])).collect();
    write_all(db, id, &ids)
}

pub fn compact_all_lists(db: &Db, uid: &str) -> Result<(), AppError> {
    let rows = db.query("SELECT id FROM videos_lists WHERE user_id = ?1", &[Value::text(uid)])?;
    for r in &rows {
        let id = as_text(&r[0]);
        compact(db, &id)?;
        crate::search::list_changed(db, uid, &id);
    }
    Ok(())
}

/// A list by name (case and part of the name match), for the assistant.
pub fn find(db: &Db, uid: &str, name: &str) -> Result<Option<(String, String)>, AppError> {
    let want = name.trim().to_lowercase();
    if want.is_empty() {
        return Ok(None);
    }
    if matches!(want.as_str(), "watch later" | "later" | "guarda più tardi" | "da guardare") {
        let id = later_id(db, uid)?;
        return Ok(Some((id, "Watch later".into())));
    }
    let rows = db.query("SELECT id, name FROM videos_lists WHERE user_id = ?1", &[Value::text(uid)])?;
    let all: Vec<(String, String)> = rows.iter().map(|r| (as_text(&r[0]), as_text(&r[1]))).collect();
    Ok(all
        .iter()
        .find(|(_, n)| n.to_lowercase() == want)
        .or_else(|| all.iter().find(|(_, n)| n.to_lowercase().contains(&want)))
        .cloned())
}
