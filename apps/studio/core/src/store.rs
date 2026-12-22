//! Shared SQLite data layer for the plugin-owned `studio_tracks` table.
//!
//! Both the agent tools and the REST routes read/write through these helpers so
//! the AI and the Studio window always observe the same rows.

use lite_compat::db::{Db, Value as Cell};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};
use serde_json::{json, Value};

/// Row shape: id, title, bpm, steps, tuning, duration_ms, wav, config_json, updated_at.
pub type Row = (
    String,
    String,
    f64,
    i64,
    String,
    i64,
    Option<Vec<u8>>,
    String,
    String,
);

/// Summarize a stored config into (voice count, kinds).
fn config_summary(config_json: &str) -> (usize, Vec<String>) {
    let parsed: Value = serde_json::from_str(config_json).unwrap_or(Value::Null);
    let mut kinds = Vec::new();
    if let Some(arr) = parsed.get("voices").and_then(|v| v.as_array()) {
        for v in arr {
            if let Some(k) = v.get("kind").and_then(|k| k.as_str()) {
                kinds.push(k.to_string());
            }
        }
    }
    (kinds.len(), kinds)
}

/// Compact metadata for list/get payloads.
pub fn meta_json(r: &Row) -> Value {
    let (voices, kinds) = config_summary(&r.7);
    json!({
        "track_id": r.0,
        "title": r.1,
        "bpm": r.2,
        "steps": r.3,
        "tuning": r.4,
        "duration_ms": r.5,
        "has_audio": r.6.is_some(),
        "voices": voices,
        "kinds": kinds,
        "updated_at": r.8,
    })
}

/// Metadata plus the full `config` object (for reloading a track into the grid).
pub fn full_json(r: &Row) -> Value {
    let mut v = meta_json(r);
    if let Some(obj) = v.as_object_mut() {
        let cfg: Value = serde_json::from_str(&r.7).unwrap_or_else(|_| json!({}));
        obj.insert("config".into(), cfg);
    }
    v
}















// ─────────────────────────────────────────────────────────────
// Arrangements (multi-clip timeline layouts)
// ─────────────────────────────────────────────────────────────

/// Arrangement row: id, title, bpm, length_beats, master, config_json, updated_at.
pub type ArrRow = (String, String, f64, f64, f64, String, String);

fn arr_cfg(r: &ArrRow) -> Value {
    serde_json::from_str(&r.5).unwrap_or(json!({}))
}

/// Compact metadata for the arrangement list.
pub fn arr_meta_json(r: &ArrRow) -> Value {
    let cfg = arr_cfg(r);
    let tracks = cfg.get("tracks").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
    let clips = cfg.get("clips").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
    json!({
        "id": r.0, "title": r.1, "bpm": r.2, "length_beats": r.3, "master": r.4,
        "tracks": tracks, "clips": clips, "updated_at": r.6,
    })
}

/// Full arrangement for loading: the stored config (tracks, clips, master
/// fx, returns, …) with the row's id/metadata on top.
pub fn arr_full_json(r: &ArrRow) -> Value {
    let mut cfg = arr_cfg(r);
    if !cfg.is_object() {
        cfg = json!({});
    }
    if let Some(o) = cfg.as_object_mut() {
        o.insert("id".into(), json!(r.0));
        o.insert("title".into(), json!(r.1));
        o.insert("bpm".into(), json!(r.2));
        o.insert("length_beats".into(), json!(r.3));
        o.insert("master".into(), json!(r.4));
        o.insert("updated_at".into(), json!(r.6));
        o.entry("tracks").or_insert(json!([]));
        o.entry("clips").or_insert(json!([]));
    }
    cfg
}











// ─────────────────────────────────────────────────────────────
// Presets (named parameter snapshots per instrument kind)
// ─────────────────────────────────────────────────────────────

/// Preset row: id, kind, name, params_json.
pub type PresetRow = (String, String, String, String);

pub fn preset_json(r: &PresetRow) -> Value {
    let params: Value = serde_json::from_str(&r.3).unwrap_or(json!({}));
    json!({ "id": r.0, "kind": r.1, "name": r.2, "params": params })
}

// ─────────────────────────────────────────────────────────────
// Queries (LiteAura's SQL, through the synchronous `Db`)
// ─────────────────────────────────────────────────────────────

fn real(v: &Cell) -> f64 {
    as_text(v).parse().unwrap_or(0.0)
}

fn num(v: f64) -> Cell {
    // The column's REAL affinity turns the text back into a number.
    Cell::text(v.to_string())
}

/// `wav` is only read by [`audio`]: rows say whether there is one.
const TRACK: &str = "SELECT id, title, bpm, steps, tuning, duration_ms, wav IS NOT NULL, config_json, updated_at FROM studio_tracks";

fn track(r: &[Cell]) -> Row {
    let has = (as_int(&r[6]) != 0).then(Vec::new);
    (as_text(&r[0]), as_text(&r[1]), real(&r[2]), as_int(&r[3]), as_text(&r[4]), as_int(&r[5]), has, as_text(&r[7]), as_text(&r[8]))
}

fn first(db: &Db, sql: &str, params: &[Cell]) -> Result<Option<String>, AppError> {
    Ok(db.query(sql, params)?.first().map(|r| as_text(&r[0])))
}

/// List the user's tracks, newest first.
pub fn list(db: &Db, user: &str) -> Result<Vec<Row>, AppError> {
    Ok(db.query(&format!("{TRACK} WHERE user_id = ?1 ORDER BY updated_at DESC, rowid DESC LIMIT 100"), &[Cell::text(user)])?.iter().map(|r| track(r)).collect())
}

pub fn get(db: &Db, user: &str, id: &str) -> Result<Option<Row>, AppError> {
    Ok(db.query(&format!("{TRACK} WHERE id = ?1 AND user_id = ?2"), &[Cell::text(id), Cell::text(user)])?.first().map(|r| track(r)))
}

/// A track's last render, a WAV file.
pub fn audio(db: &Db, user: &str, id: &str) -> Result<Option<Vec<u8>>, AppError> {
    let rows = db.query("SELECT wav FROM studio_tracks WHERE id = ?1 AND user_id = ?2", &[Cell::text(id), Cell::text(user)])?;
    Ok(rows.into_iter().next().and_then(|r| r.into_iter().next()).and_then(|v| match v {
        Cell::Blob(b) => Some(b),
        _ => None,
    }))
}

fn resolve(db: &Db, table: &str, user: &str, id_or_title: &str) -> Result<Option<String>, AppError> {
    let v = id_or_title.trim();
    if v.is_empty() {
        return Ok(None);
    }
    let p = [Cell::text(v), Cell::text(user)];
    if let Some(id) = first(db, &format!("SELECT id FROM {table} WHERE id = ?1 AND user_id = ?2"), &p)? {
        return Ok(Some(id));
    }
    first(db, &format!("SELECT id FROM {table} WHERE lower(title) = lower(?1) AND user_id = ?2 ORDER BY updated_at DESC, rowid DESC LIMIT 1"), &p)
}

/// Resolve an `id_or_title` param to a real id (accepts UUID or exact title).
pub fn resolve_id(db: &Db, user: &str, id_or_title: &str) -> Result<Option<String>, AppError> {
    resolve(db, "studio_tracks", user, id_or_title)
}

/// Insert a freshly rendered track.
pub fn insert(db: &Db, id: &str, user: &str, cfg: &crate::engine::TrackConfig, title: &str, duration_ms: i64, wav: Vec<u8>) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO studio_tracks (id, user_id, title, bpm, steps, tuning, config_json, duration_ms, wav) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        &[
            Cell::text(id),
            Cell::text(user),
            Cell::text(title),
            num(cfg.bpm),
            Cell::Int(cfg.steps as i64),
            Cell::text(&cfg.tuning),
            Cell::text(serde_json::to_string(cfg)?),
            Cell::Int(duration_ms),
            Cell::blob(wav),
        ],
    )?;
    Ok(())
}

/// Update a track's editable fields without re-rendering. True when a row changed.
pub fn update_config(db: &Db, id: &str, user: &str, cfg: &crate::engine::TrackConfig, title: &str) -> Result<bool, AppError> {
    let n = db.execute(
        "UPDATE studio_tracks SET title = ?3, bpm = ?4, steps = ?5, tuning = ?6, config_json = ?7, wav = NULL, duration_ms = 0, updated_at = datetime('now') WHERE id = ?1 AND user_id = ?2",
        &[Cell::text(id), Cell::text(user), Cell::text(title), num(cfg.bpm), Cell::Int(cfg.steps as i64), Cell::text(&cfg.tuning), Cell::text(serde_json::to_string(cfg)?)],
    )?;
    Ok(n > 0)
}

/// Replace a track's rendered audio. True when a row changed.
pub fn update_render(db: &Db, id: &str, user: &str, duration_ms: i64, wav: Vec<u8>) -> Result<bool, AppError> {
    let n = db.execute(
        "UPDATE studio_tracks SET wav = ?3, duration_ms = ?4, updated_at = datetime('now') WHERE id = ?1 AND user_id = ?2",
        &[Cell::text(id), Cell::text(user), Cell::blob(wav), Cell::Int(duration_ms)],
    )?;
    Ok(n > 0)
}

fn remove(db: &Db, table: &str, name: &str, id: &str, user: &str) -> Result<Option<String>, AppError> {
    let p = [Cell::text(id), Cell::text(user)];
    let title = first(db, &format!("SELECT {name} FROM {table} WHERE id = ?1 AND user_id = ?2"), &p)?;
    let n = db.execute(&format!("DELETE FROM {table} WHERE id = ?1 AND user_id = ?2"), &p)?;
    Ok(title.filter(|_| n > 0))
}

/// Delete a track. Its title when a row was removed.
pub fn delete(db: &Db, id: &str, user: &str) -> Result<Option<String>, AppError> {
    remove(db, "studio_tracks", "title", id, user)
}

const ARR: &str = "SELECT id, title, bpm, length_beats, master, config_json, updated_at FROM studio_arrangements";

fn arr(r: &[Cell]) -> ArrRow {
    (as_text(&r[0]), as_text(&r[1]), real(&r[2]), real(&r[3]), real(&r[4]), as_text(&r[5]), as_text(&r[6]))
}

pub fn list_arrangements(db: &Db, user: &str) -> Result<Vec<ArrRow>, AppError> {
    Ok(db.query(&format!("{ARR} WHERE user_id = ?1 ORDER BY updated_at DESC, rowid DESC LIMIT 100"), &[Cell::text(user)])?.iter().map(|r| arr(r)).collect())
}

pub fn get_arrangement(db: &Db, user: &str, id: &str) -> Result<Option<ArrRow>, AppError> {
    Ok(db.query(&format!("{ARR} WHERE id = ?1 AND user_id = ?2"), &[Cell::text(id), Cell::text(user)])?.first().map(|r| arr(r)))
}

/// Resolve an `id_or_title` param to a real arrangement id (UUID or exact title).
pub fn resolve_arrangement_id(db: &Db, user: &str, id_or_title: &str) -> Result<Option<String>, AppError> {
    resolve(db, "studio_arrangements", user, id_or_title)
}

fn arr_cells(id: &str, user: &str, title: &str, a: &crate::engine::Arrangement) -> Result<[Cell; 7], AppError> {
    Ok([Cell::text(id), Cell::text(user), Cell::text(title), num(a.bpm), num(a.length_beats), num(a.master as f64), Cell::text(serde_json::to_string(a)?)])
}

pub fn insert_arrangement(db: &Db, id: &str, user: &str, title: &str, a: &crate::engine::Arrangement) -> Result<(), AppError> {
    db.execute("INSERT INTO studio_arrangements (id, user_id, title, bpm, length_beats, master, config_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)", &arr_cells(id, user, title, a)?)?;
    Ok(())
}

pub fn update_arrangement(db: &Db, id: &str, user: &str, title: &str, a: &crate::engine::Arrangement) -> Result<bool, AppError> {
    let n = db.execute(
        "UPDATE studio_arrangements SET title = ?3, bpm = ?4, length_beats = ?5, master = ?6, config_json = ?7, updated_at = datetime('now') WHERE id = ?1 AND user_id = ?2",
        &arr_cells(id, user, title, a)?,
    )?;
    Ok(n > 0)
}

pub fn delete_arrangement(db: &Db, id: &str, user: &str) -> Result<Option<String>, AppError> {
    remove(db, "studio_arrangements", "title", id, user)
}

pub fn list_presets(db: &Db, user: &str) -> Result<Vec<PresetRow>, AppError> {
    let rows = db.query("SELECT id, kind, name, params_json FROM studio_presets WHERE user_id = ?1 ORDER BY kind, name LIMIT 500", &[Cell::text(user)])?;
    Ok(rows.iter().map(|r| (as_text(&r[0]), as_text(&r[1]), as_text(&r[2]), as_text(&r[3]))).collect())
}

pub fn insert_preset(db: &Db, id: &str, user: &str, kind: &str, name: &str, params_json: &str) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO studio_presets (id, user_id, kind, name, params_json) VALUES (?1, ?2, ?3, ?4, ?5)",
        &[Cell::text(id), Cell::text(user), Cell::text(kind), Cell::text(name), Cell::text(params_json)],
    )?;
    Ok(())
}

pub fn delete_preset(db: &Db, id: &str, user: &str) -> Result<Option<String>, AppError> {
    remove(db, "studio_presets", "name", id, user)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The first eight letters of a new id, for tracks inside an arrangement.
pub fn short_id() -> String {
    new_id()[..8].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{parse_arrangement, parse_config};

    #[test]
    fn tracks_arrangements_and_presets_are_kept() {
        let dir = std::env::temp_dir().join(format!("studio-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open_file(&dir.join("studio.db")).unwrap();
        db.migrate(crate::MIGRATIONS).unwrap();
        let cfg = parse_config(&json!({ "title": "Beat", "bpm": 97.5, "voices": [{ "kind": "kick" }, { "kind": "bass" }] })).unwrap();
        insert(&db, "a", "u", &cfg, "Beat", 1200, vec![1, 2, 3]).unwrap();
        let id = resolve_id(&db, "u", "beat").unwrap().unwrap();
        let row = get(&db, "u", &id).unwrap().unwrap();
        assert_eq!((row.2, row.5, meta_json(&row)["has_audio"].clone(), meta_json(&row)["kinds"].clone()), (97.5, 1200, json!(true), json!(["kick", "bass"])));
        assert_eq!(audio(&db, "u", "a").unwrap(), Some(vec![1, 2, 3]));
        assert!(update_config(&db, "a", "u", &cfg, "Beat 2").unwrap());
        assert_eq!(audio(&db, "u", "a").unwrap(), None);
        assert!(update_render(&db, "a", "u", 5, vec![9]).unwrap());
        assert_eq!(list(&db, "other").unwrap().len(), 0);
        assert_eq!(delete(&db, "a", "u").unwrap().as_deref(), Some("Beat 2"));
        assert!(get(&db, "u", "a").unwrap().is_none() && delete(&db, "a", "u").unwrap().is_none());

        let arr = parse_arrangement(&json!({ "title": "Song", "bpm": 101, "length_beats": 8, "tracks": [{ "id": "t" }], "clips": [] })).unwrap();
        insert_arrangement(&db, "s", "u", "Song", &arr).unwrap();
        assert!(update_arrangement(&db, "s", "u", "Song 2", &arr).unwrap());
        let row = get_arrangement(&db, "u", &resolve_arrangement_id(&db, "u", "SONG 2").unwrap().unwrap()).unwrap().unwrap();
        let v = arr_full_json(&row);
        assert_eq!((v["title"].as_str(), v["bpm"].as_f64(), v["tracks"].as_array().unwrap().len()), (Some("Song 2"), Some(101.0), 1));
        assert_eq!(delete_arrangement(&db, "s", "u").unwrap().as_deref(), Some("Song 2"));

        insert_preset(&db, "p", "u", "bass", "Deep", "{\"level\":0.5}").unwrap();
        assert_eq!(preset_json(&list_presets(&db, "u").unwrap()[0])["params"]["level"], 0.5);
        assert_eq!(delete_preset(&db, "p", "u").unwrap().as_deref(), Some("Deep"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
