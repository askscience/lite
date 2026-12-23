//! The library: which folders are indexed and the incremental scan that
//! keeps `photos_items` in step with the files.
//!
//! A scan lists every photo and video under the folders (hidden folders
//! skipped, symlinked folders not followed), reads only the new files and
//! those whose size or modification time changed (EXIF in batches, paced
//! by the caller), and drops rows whose file is gone. A file on a
//! removable drive that is not plugged in is kept, marked offline, so its
//! albums and favourite survive until the drive comes back. Items in the
//! trash are not touched.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde::Serialize;
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};

use crate::media::{self, Kind};
use crate::{meta, paths};

pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/* ── Settings and folders ────────────────────────────────────── */

pub fn setting(db: &Db, uid: &str, key: &str) -> Option<String> {
    db.query(
        "SELECT value FROM photos_settings WHERE user_id = ?1 AND key = ?2",
        &[Value::text(uid), Value::text(key)],
    )
    .ok()?
    .first()
    .map(|r| as_text(&r[0]))
}

pub fn set_setting(db: &Db, uid: &str, key: &str, value: &str) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO photos_settings (user_id, key, value) VALUES (?1, ?2, ?3) \
         ON CONFLICT(user_id, key) DO UPDATE SET value = excluded.value",
        &[Value::text(uid), Value::text(key), Value::text(value)],
    )?;
    Ok(())
}

/// Place names looked up online (on unless turned off).
pub fn online_places(db: &Db, uid: &str) -> bool {
    setting(db, uid, "online_places").as_deref() != Some("0")
}

/// Whether removable drives' DCIM folders are indexed (on unless off).
pub fn include_drives(db: &Db, uid: &str) -> bool {
    setting(db, uid, "include_drives").as_deref() != Some("0")
}

/// The user's own folders (on top of the defaults).
pub fn extra_folders(db: &Db, uid: &str, home: &Path) -> Vec<PathBuf> {
    db.query("SELECT path FROM photos_folders WHERE user_id = ?1 ORDER BY path", &[Value::text(uid)])
        .unwrap_or_default()
        .iter()
        .map(|r| PathBuf::from(as_text(&r[0])))
        .filter(|p| paths::folder_allowed(home, p))
        .collect()
}

/// Every folder the scan walks: the default picture folders that exist,
/// the user's folders, and the DCIM of each mounted drive.
pub fn roots(db: &Db, uid: &str, home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = paths::default_folders(home).into_iter().filter(|p| p.is_dir()).collect();
    for p in extra_folders(db, uid, home) {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    if include_drives(db, uid) {
        for p in paths::removable_dcim(home) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    // A folder inside another is walked once.
    let all = out.clone();
    out.retain(|p| !all.iter().any(|q| q != p && p.starts_with(q)));
    out
}

pub fn add_folder(db: &Db, uid: &str, home: &Path, raw: &str) -> Result<PathBuf, AppError> {
    let p = paths::resolve_folder(home, raw).map_err(AppError::BadRequest)?;
    db.execute(
        "INSERT OR IGNORE INTO photos_folders (user_id, path) VALUES (?1, ?2)",
        &[Value::text(uid), Value::text(p.to_string_lossy())],
    )?;
    Ok(p)
}

/// Stop indexing a folder; its items leave the library (files untouched).
pub fn remove_folder(db: &Db, uid: &str, home: &Path, raw: &str) -> Result<usize, AppError> {
    let p = paths::resolve_folder(home, raw).map_err(AppError::BadRequest)?;
    db.execute(
        "DELETE FROM photos_folders WHERE user_id = ?1 AND path = ?2",
        &[Value::text(uid), Value::text(p.to_string_lossy())],
    )?;
    let still: Vec<PathBuf> = roots(db, uid, home);
    let rows = db.query(
        "SELECT id, path FROM photos_items WHERE user_id = ?1 AND trashed_at IS NULL",
        &[Value::text(uid)],
    )?;
    let gone: Vec<i64> = rows
        .iter()
        .filter(|r| {
            let path = PathBuf::from(as_text(&r[1]));
            path.starts_with(&p) && !still.iter().any(|f| path.starts_with(f))
        })
        .map(|r| as_int(&r[0]))
        .collect();
    remove_items(db, uid, &gone)?;
    Ok(gone.len())
}

pub fn folders_json(db: &Db, uid: &str, home: &Path) -> Json {
    let defaults: Vec<Json> = paths::default_folders(home)
        .iter()
        .filter(|p| p.is_dir())
        .map(|p| json!({ "path": p.to_string_lossy(), "display": paths::display(home, p), "kind": "default" }))
        .collect();
    let extra: Vec<Json> = extra_folders(db, uid, home)
        .iter()
        .map(|p| json!({ "path": p.to_string_lossy(), "display": paths::display(home, p), "kind": "custom", "exists": p.is_dir() }))
        .collect();
    let drives: Vec<Json> = paths::removable_dcim(home)
        .iter()
        .map(|p| json!({ "path": p.to_string_lossy(), "display": paths::display(home, p), "kind": "drive" }))
        .collect();
    json!({
        "defaults": defaults,
        "folders": extra,
        "drives": drives,
        "include_drives": include_drives(db, uid),
        "online_places": online_places(db, uid),
    })
}

/* ── Scan status ─────────────────────────────────────────────── */

#[derive(Debug, Clone, Default, Serialize)]
pub struct ScanStatus {
    pub running: bool,
    pub phase: String,
    pub total: usize,
    pub done: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub finished_at: Option<i64>,
    pub error: Option<String>,
}

fn statuses() -> &'static Mutex<HashMap<String, ScanStatus>> {
    static S: OnceLock<Mutex<HashMap<String, ScanStatus>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn scan_status(uid: &str) -> ScanStatus {
    statuses().lock().map(|s| s.get(uid).cloned().unwrap_or_default()).unwrap_or_default()
}

fn update_status(uid: &str, f: impl FnOnce(&mut ScanStatus)) {
    if let Ok(mut s) = statuses().lock() {
        f(s.entry(uid.to_string()).or_default());
    }
}

/// Claim the scan slot for a user; false when one is already running.
pub fn begin_scan(uid: &str) -> bool {
    let Ok(mut s) = statuses().lock() else { return false };
    let st = s.entry(uid.to_string()).or_default();
    if st.running {
        return false;
    }
    *st = ScanStatus { running: true, phase: "listing".into(), ..Default::default() };
    true
}

/* ── Walk and plan ───────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq)]
pub struct FileInfo {
    pub path: PathBuf,
    pub size: i64,
    pub mtime: i64,
}

/// The file at `path` as it is now.
pub fn file_info(path: &Path) -> Option<FileInfo> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let mtime = meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
    Some(FileInfo { path: path.to_path_buf(), size: meta.len() as i64, mtime })
}

const MAX_FILES: usize = 400_000;
const MAX_DEPTH: usize = 32;

pub fn walk(roots: &[PathBuf]) -> Vec<FileInfo> {
    let mut out = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut stack: Vec<(PathBuf, usize)> = roots.iter().map(|r| (r.clone(), 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_DEPTH || !seen.insert(dir.clone()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || name == "@eaDir" {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() {
                stack.push((path, depth + 1));
            } else if (ft.is_file() || ft.is_symlink()) && media::kind_of(&path).is_some() {
                let Ok(meta) = std::fs::metadata(&path) else { continue };
                if !meta.is_file() || meta.len() == 0 {
                    continue;
                }
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                out.push(FileInfo { path, size: meta.len() as i64, mtime });
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// A row already indexed: id, size, mtime.
pub type Existing = HashMap<String, (i64, i64, i64)>;

#[derive(Debug, Default)]
pub struct ScanPlan {
    pub to_read: Vec<(Option<i64>, FileInfo)>,
    /// Gone from a folder that is still there.
    pub removed: Vec<i64>,
    /// Gone because their drive is not plugged in.
    pub offline: Vec<i64>,
    /// Present again (clear the offline flag).
    pub present: Vec<i64>,
    pub unchanged: usize,
}

/// `reachable(path)` says whether the folder a missing file lived in can be
/// read (a missing file on an unplugged drive is offline, not deleted).
pub fn plan(existing: &Existing, files: &[FileInfo], full: bool, reachable: impl Fn(&Path) -> bool) -> ScanPlan {
    let mut p = ScanPlan::default();
    let mut seen: HashSet<&str> = HashSet::new();
    for f in files {
        let key = f.path.to_string_lossy();
        match existing.get(key.as_ref()) {
            Some((id, size, mtime)) => {
                if let Some((k, _)) = existing.get_key_value(key.as_ref()) {
                    seen.insert(k.as_str());
                }
                p.present.push(*id);
                if full || *size != f.size || *mtime != f.mtime {
                    p.to_read.push((Some(*id), f.clone()));
                } else {
                    p.unchanged += 1;
                }
            }
            None => p.to_read.push((None, f.clone())),
        }
    }
    for (path, (id, _, _)) in existing {
        if seen.contains(path.as_str()) {
            continue;
        }
        if reachable(Path::new(path)) {
            p.removed.push(*id);
        } else {
            p.offline.push(*id);
        }
    }
    p.removed.sort();
    p.offline.sort();
    p
}

/// Delete rows (not files) and everything that points at them.
pub fn remove_items(db: &Db, uid: &str, ids: &[i64]) -> Result<(), AppError> {
    for id in ids {
        let args = [Value::text(uid), Value::Int(*id)];
        db.execute("DELETE FROM photos_items WHERE user_id = ?1 AND id = ?2", &args)?;
        db.execute(
            "DELETE FROM photos_album_items WHERE item_id = ?2 AND album_id IN \
             (SELECT id FROM photos_albums WHERE user_id = ?1)",
            &args,
        )?;
        db.execute("UPDATE photos_albums SET cover_id = NULL WHERE user_id = ?1 AND cover_id = ?2", &args)?;
    }
    Ok(())
}

/* ── Reading one file ────────────────────────────────────────── */

/// Everything stored for a file, read off the plugin thread.
#[derive(Debug, Clone)]
pub struct ReadResult {
    pub id: Option<i64>,
    pub file: FileInfo,
    pub kind: Kind,
    pub meta: meta::PhotoMeta,
    pub duration_ms: i64,
    pub taken: String,
    pub date_source: &'static str,
}

pub fn read_file(id: Option<i64>, file: FileInfo) -> Option<ReadResult> {
    let kind = media::kind_of(&file.path)?;
    let name = file.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut m = meta::PhotoMeta { orientation: 1, ..Default::default() };
    let mut duration_ms = 0;
    let mut taken: Option<(String, &'static str)> = None;
    match kind {
        Kind::Photo => {
            m = meta::read_photo(&file.path);
            if let Some(t) = m.taken.clone() {
                taken = Some((t, "exif"));
            }
        }
        Kind::Video => {
            if let Some(v) = media::video_info(&file.path) {
                duration_ms = v.duration_ms;
                m.width = v.width;
                m.height = v.height;
                m.make = v.make;
                m.model = v.model;
                if let Some((lat, lon)) = v.location {
                    m.lat = Some(lat);
                    m.lon = Some(lon);
                }
                if let Some(c) = v.created.as_deref().and_then(meta::utc_to_local_wall) {
                    taken = Some((c, "video"));
                }
            }
        }
    }
    let (taken, date_source) = taken
        .or_else(|| meta::date_from_name(&name).map(|d| (d, "name")))
        .unwrap_or_else(|| (meta::local_wall(file.mtime), "file"));
    Some(ReadResult { id, file, kind, meta: m, duration_ms, taken, date_source })
}

/// The place grid cell of a location (about 5 km).
pub fn place_key(lat: f64, lon: f64) -> String {
    let r = |v: f64| (v * 20.0).round() / 20.0;
    format!("{:.2},{:.2}", r(lat), r(lon))
}

pub fn upsert(db: &Db, uid: &str, r: &ReadResult) -> Result<i64, AppError> {
    let path = r.file.path.to_string_lossy().into_owned();
    let folder = r.file.path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let name = r.file.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = media::ext_of(&r.file.path);
    let m = &r.meta;
    let opt_f = |v: Option<f64>| v.map(|x| Value::text(format!("{x}"))).unwrap_or(Value::Null);
    let key = match (m.lat, m.lon) {
        (Some(a), Some(b)) => place_key(a, b),
        _ => String::new(),
    };
    let ts = meta::wall_ts(&r.taken).unwrap_or(r.file.mtime);
    db.execute(
        "INSERT INTO photos_items (user_id, path, folder, name, ext, kind, file_size, file_mtime, taken_at, taken_ts, \
           date_source, offset_min, width, height, orientation, duration_ms, make, model, lens, focal_mm, f_number, \
           exposure, iso, lat, lon, alt, place_key, added_at, offline) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, \
           CAST(?20 AS REAL), CAST(?21 AS REAL), ?22, ?23, CAST(?24 AS REAL), CAST(?25 AS REAL), CAST(?26 AS REAL), ?27, ?28, 0) \
         ON CONFLICT(user_id, path) DO UPDATE SET folder = excluded.folder, name = excluded.name, ext = excluded.ext, \
           kind = excluded.kind, file_size = excluded.file_size, file_mtime = excluded.file_mtime, \
           taken_at = excluded.taken_at, taken_ts = excluded.taken_ts, date_source = excluded.date_source, \
           offset_min = excluded.offset_min, width = excluded.width, height = excluded.height, \
           orientation = excluded.orientation, duration_ms = excluded.duration_ms, make = excluded.make, \
           model = excluded.model, lens = excluded.lens, focal_mm = excluded.focal_mm, f_number = excluded.f_number, \
           exposure = excluded.exposure, iso = excluded.iso, lat = excluded.lat, lon = excluded.lon, alt = excluded.alt, \
           place_key = excluded.place_key, offline = 0",
        &[
            Value::text(uid),
            Value::text(&path),
            Value::text(folder),
            Value::text(name),
            Value::text(ext),
            Value::text(r.kind.as_str()),
            Value::Int(r.file.size),
            Value::Int(r.file.mtime),
            Value::text(&r.taken),
            Value::Int(ts),
            Value::text(r.date_source),
            m.offset_min.map(|o| Value::Int(i64::from(o))).unwrap_or(Value::Null),
            Value::Int(m.width),
            Value::Int(m.height),
            Value::Int(m.orientation),
            Value::Int(r.duration_ms),
            Value::text(&m.make),
            Value::text(&m.model),
            Value::text(&m.lens),
            opt_f(m.focal_mm),
            opt_f(m.f_number),
            Value::text(&m.exposure),
            m.iso.map(Value::Int).unwrap_or(Value::Null),
            opt_f(m.lat),
            opt_f(m.lon),
            opt_f(m.alt),
            Value::text(key),
            Value::Int(now_secs()),
        ],
    )?;
    let rows = db.query(
        "SELECT id FROM photos_items WHERE user_id = ?1 AND path = ?2",
        &[Value::text(uid), Value::text(&path)],
    )?;
    Ok(rows.first().map(|r| as_int(&r[0])).unwrap_or(0))
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct ScanReport {
    pub total: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub offline: usize,
    pub unchanged: usize,
}

/// Bring the index in step with the folders. The caller claims the slot
/// with [`begin_scan`] first.
pub fn scan(db: &Db, uid: &str, home: &Path, full: bool) -> Result<ScanReport, AppError> {
    scan_paced(db, uid, home, full, &mut |_| {})
}

/// [`scan`], calling `pace` after every batch of files read (with the
/// status so far): the window's indexer sleeps there, so a big first scan
/// never takes the netbook's two cores from the user.
pub fn scan_paced(db: &Db, uid: &str, home: &Path, full: bool, pace: &mut dyn FnMut(&ScanStatus)) -> Result<ScanReport, AppError> {
    let result = scan_inner(db, uid, home, full, pace);
    // New, changed or gone photos move album counts and places.
    crate::search::refresh(db, uid);
    let now = now_secs();
    match &result {
        Ok(rep) => update_status(uid, |s| {
            s.running = false;
            s.phase = "done".into();
            s.total = rep.total;
            s.done = rep.total;
            s.finished_at = Some(now);
            s.error = None;
        }),
        Err(e) => update_status(uid, |s| {
            s.running = false;
            s.phase = "failed".into();
            s.finished_at = Some(now);
            s.error = Some(e.to_string());
        }),
    }
    result
}

fn scan_inner(db: &Db, uid: &str, home: &Path, full: bool, pace: &mut dyn FnMut(&ScanStatus)) -> Result<ScanReport, AppError> {
    let roots = roots(db, uid, home);
    let files = walk(&roots);
    let existing: Existing = db
        .query(
            "SELECT path, id, file_size, file_mtime FROM photos_items WHERE user_id = ?1 AND trashed_at IS NULL",
            &[Value::text(uid)],
        )?
        .iter()
        .map(|r| (as_text(&r[0]), (as_int(&r[1]), as_int(&r[2]), as_int(&r[3]))))
        .collect();
    // A missing file is deleted when a walked root holds it (the folder
    // was read and the file is not there); a file on a drive that is not
    // plugged in is offline instead, kept with its albums and favourite.
    let reachable = |p: &Path| roots.iter().any(|r| p.starts_with(r) && r.is_dir()) || !paths::is_removable(p);
    let plan = plan(&existing, &files, full, reachable);
    let mut rep = ScanReport { total: files.len(), unchanged: plan.unchanged, ..Default::default() };
    update_status(uid, |s| {
        s.phase = "reading".into();
        s.total = plan.to_read.len();
    });
    let mut done = 0usize;
    for chunk in plan.to_read.chunks(32) {
        let results: Vec<ReadResult> = chunk.iter().cloned().filter_map(|(id, f)| read_file(id, f)).collect();
        db.execute("BEGIN", &[])?;
        for r in &results {
            if upsert(db, uid, r).is_ok() {
                if r.id.is_none() {
                    rep.added += 1;
                } else {
                    rep.updated += 1;
                }
            }
        }
        db.execute("COMMIT", &[])?;
        done += chunk.len();
        let (a, u) = (rep.added, rep.updated);
        update_status(uid, |s| {
            s.done = done;
            s.added = a;
            s.updated = u;
        });
        pace(&scan_status(uid));
    }
    db.execute("BEGIN", &[])?;
    for id in &plan.present {
        db.execute(
            "UPDATE photos_items SET offline = 0 WHERE user_id = ?1 AND id = ?2 AND offline = 1",
            &[Value::text(uid), Value::Int(*id)],
        )?;
    }
    for id in &plan.offline {
        db.execute(
            "UPDATE photos_items SET offline = 1 WHERE user_id = ?1 AND id = ?2",
            &[Value::text(uid), Value::Int(*id)],
        )?;
    }
    db.execute("COMMIT", &[])?;
    remove_items(db, uid, &plan.removed)?;
    rep.removed = plan.removed.len();
    rep.offline = plan.offline.len();
    let removed = rep.removed;
    update_status(uid, |s| s.removed = removed);
    set_setting(db, uid, "last_scan", &now_secs().to_string())?;
    Ok(rep)
}

/// Re-read one item after its file changed (rotation).
pub fn reread(db: &Db, uid: &str, id: i64) -> Result<(), AppError> {
    let rows = db.query(
        "SELECT path FROM photos_items WHERE user_id = ?1 AND id = ?2",
        &[Value::text(uid), Value::Int(id)],
    )?;
    let path = PathBuf::from(as_text(&rows.first().ok_or_else(|| AppError::NotFound("photo not found".into()))?[0]));
    let file = file_info(&path).ok_or_else(|| AppError::NotFound("file not found".into()))?;
    let r = read_file(Some(id), file).ok_or_else(|| AppError::Internal("unreadable file".into()))?;
    upsert(db, uid, &r)?;
    Ok(())
}

#[cfg(test)]
pub mod test_db {
    //! A throwaway database with the plugin's migrations applied.
    use super::*;

    pub fn open(dir: &Path) -> Db {
        let path = dir.join("photos-test.db");
        let db = Db::open(&format!("sqlite://{}", path.display())).unwrap();
        let migrations = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut files: Vec<_> = std::fs::read_dir(&migrations).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        for f in files {
            let sql = std::fs::read_to_string(&f).unwrap();
            let without_comments: String =
                sql.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
            for stmt in without_comments.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                db.execute(stmt, &[]).unwrap_or_else(|e| panic!("{stmt}: {e}"));
            }
        }
        db
    }
}

#[cfg(test)]
pub mod fixtures {
    use std::path::Path;

    /// A small JPEG, optionally with an EXIF block (date, camera, GPS).
    pub fn jpeg(path: &Path, w: u32, h: u32, exif: Option<(&str, f64, f64)>) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7) as u8, (y * 5) as u8, 90]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageOutputFormat::Jpeg(85)).unwrap();
        let mut data = out.into_inner();
        if let Some((date, lat, lon)) = exif {
            let app1 = exif_app1(date, lat, lon);
            data.splice(2..2, app1);
        }
        std::fs::write(path, data).unwrap();
    }

    /// An APP1 segment with Make, Model, Orientation, DateTimeOriginal and GPS.
    fn exif_app1(date: &str, lat: f64, lon: f64) -> Vec<u8> {
        use exif::experimental::Writer;
        use exif::{Field, In, Rational, Tag, Value};
        let dms = |v: f64| {
            let v = v.abs();
            let d = v.floor();
            let m = ((v - d) * 60.0).floor();
            let s = ((v - d) * 60.0 - m) * 60.0;
            Value::Rational(vec![
                Rational { num: d as u32, denom: 1 },
                Rational { num: m as u32, denom: 1 },
                Rational { num: (s * 1000.0).round() as u32, denom: 1000 },
            ])
        };
        let fields = vec![
            Field { tag: Tag::Make, ifd_num: In::PRIMARY, value: Value::Ascii(vec![b"Canon".to_vec()]) },
            Field { tag: Tag::Model, ifd_num: In::PRIMARY, value: Value::Ascii(vec![b"EOS R6".to_vec()]) },
            Field { tag: Tag::Orientation, ifd_num: In::PRIMARY, value: Value::Short(vec![1]) },
            Field { tag: Tag::DateTimeOriginal, ifd_num: In::PRIMARY, value: Value::Ascii(vec![date.as_bytes().to_vec()]) },
            Field { tag: Tag::GPSLatitudeRef, ifd_num: In::PRIMARY, value: Value::Ascii(vec![if lat < 0.0 { b"S".to_vec() } else { b"N".to_vec() }]) },
            Field { tag: Tag::GPSLatitude, ifd_num: In::PRIMARY, value: dms(lat) },
            Field { tag: Tag::GPSLongitudeRef, ifd_num: In::PRIMARY, value: Value::Ascii(vec![if lon < 0.0 { b"W".to_vec() } else { b"E".to_vec() }]) },
            Field { tag: Tag::GPSLongitude, ifd_num: In::PRIMARY, value: dms(lon) },
        ];
        let mut w = Writer::new();
        for f in &fields {
            w.push_field(f);
        }
        let mut buf = std::io::Cursor::new(Vec::new());
        w.write(&mut buf, false).unwrap();
        let tiff = buf.into_inner();
        let mut seg = vec![0xFF, 0xE1];
        seg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        seg.extend_from_slice(b"Exif\0\0");
        seg.extend_from_slice(&tiff);
        seg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_reads_only_new_and_changed_and_keeps_offline() {
        let mut existing = Existing::new();
        existing.insert("/h/P/a.jpg".into(), (1, 10, 100));
        existing.insert("/h/P/b.jpg".into(), (2, 10, 100));
        existing.insert("/h/P/gone.jpg".into(), (3, 10, 100));
        existing.insert("/media/u/SD/DCIM/x.jpg".into(), (4, 10, 100));
        let files = vec![
            FileInfo { path: "/h/P/a.jpg".into(), size: 10, mtime: 100 },
            FileInfo { path: "/h/P/b.jpg".into(), size: 11, mtime: 100 },
            FileInfo { path: "/h/P/new.jpg".into(), size: 5, mtime: 1 },
        ];
        let p = plan(&existing, &files, false, |p| !p.starts_with("/media"));
        assert_eq!(p.unchanged, 1);
        assert_eq!(p.to_read.len(), 2);
        assert_eq!(p.removed, vec![3]);
        assert_eq!(p.offline, vec![4]);
        assert_eq!(plan(&existing, &files, true, |_| true).to_read.len(), 3);
    }

    #[test]
    fn a_scan_indexes_exif_dates_places_and_follows_changes() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let db = test_db::open(dir.path());
        let uid = "u1";
        fixtures::jpeg(&home.join("Pictures/rome.jpg"), 40, 30, Some(("2025:07:15 10:20:30", 41.8902, 12.4923)));
        fixtures::jpeg(&home.join("Pictures/trip/IMG_20240102_090000.jpg"), 20, 20, None);
        fixtures::jpeg(&home.join("Pictures/.hidden/x.jpg"), 8, 8, None);
        std::fs::write(home.join("Pictures/notes.txt"), b"x").unwrap();
        assert!(begin_scan(uid));
        assert!(!begin_scan(uid), "one scan at a time");
        let rep = scan(&db, uid, &home, false).unwrap();
        assert_eq!(rep.added, 2);
        assert!(!scan_status(uid).running);
        let rows = db
            .query("SELECT name, taken_at, date_source, make, model, place_key, width FROM photos_items ORDER BY name", &[])
            .unwrap();
        assert_eq!(as_text(&rows[0][0]), "IMG_20240102_090000.jpg");
        assert_eq!(as_text(&rows[0][1]), "2024-01-02 09:00:00");
        assert_eq!(as_text(&rows[0][2]), "name");
        assert_eq!(as_text(&rows[1][1]), "2025-07-15 10:20:30");
        assert_eq!(as_text(&rows[1][2]), "exif");
        assert_eq!(as_text(&rows[1][3]), "Canon");
        assert_eq!(as_text(&rows[1][4]), "EOS R6");
        assert_eq!(as_text(&rows[1][5]), "41.90,12.50");
        assert_eq!(as_int(&rows[1][6]), 40);

        // Unchanged: nothing read. Deleted: removed.
        std::fs::remove_file(home.join("Pictures/trip/IMG_20240102_090000.jpg")).unwrap();
        assert!(begin_scan(uid));
        let rep = scan(&db, uid, &home, false).unwrap();
        assert_eq!((rep.added, rep.updated, rep.removed, rep.unchanged), (0, 0, 1, 1));
    }

    #[test]
    fn custom_folders_must_stay_home() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join("Foto")).unwrap();
        let db = test_db::open(dir.path());
        assert!(add_folder(&db, "u-folders", &home, "/etc").is_err());
        let p = add_folder(&db, "u-folders", &home, "~/Foto").unwrap();
        assert!(roots(&db, "u-folders", &home).contains(&p));
        fixtures::jpeg(&home.join("Foto/a.jpg"), 8, 8, None);
        assert!(begin_scan("u-folders"));
        scan(&db, "u-folders", &home, false).unwrap();
        assert_eq!(remove_folder(&db, "u-folders", &home, "~/Foto").unwrap(), 1);
    }
}
