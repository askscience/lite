//! The local video library: which folders are indexed, the incremental scan
//! that keeps `videos_items` in step with the files (names read for shows and
//! years, ffprobe for durations and codecs), and the read queries the window
//! and the assistant browse with (all videos, continue watching, shows and
//! their episodes, films, folders, favourites, recently watched, search).
//!
//! Where each video was left off (`position_ms`) and whether it was watched
//! to the end (`watched`) are kept per user; [`progress`] updates both.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde::Serialize;
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_opt_text, as_text};

use crate::media::{self, Plan, SubStream};
use crate::paths;

const ITEM_COLS: &str = "t.id, t.path, t.folder, t.ext, t.title, t.show, t.season, t.episode, t.year, t.duration_ms, \
     t.width, t.height, t.container, t.vcodec, t.acodec, t.subs, t.position_ms, t.watched, t.play_count, t.last_played, \
     CASE WHEN f.video_id IS NULL THEN 0 ELSE 1 END, t.source, t.source_id, t.remote_url, t.artwork_url, t.author, \
     t.description, t.license, t.license_url, t.page_url, t.captions_url, t.file_mtime, t.file_size, t.added_at, t.external";

const ITEM_FROM: &str = "FROM videos_items t \
     LEFT JOIN videos_favorites f ON f.user_id = t.user_id AND f.video_id = t.id";

/// Library rows only: opened files and Discover videos stay out of the
/// browsing views (they show up by id, in lists, favourites and history).
const IN_LIBRARY: &str = "t.external = 0 AND t.source = ''";

/// Episode order.
const EPISODE_ORDER: &str = "t.season, t.episode, t.title COLLATE NOCASE, t.path";

/// A video is watched once less than this much of it is left.
const WATCHED_FRACTION: f64 = 0.92;
/// A position this close to the start is not worth resuming.
const RESUME_MIN_MS: i64 = 30_000;

/// One video as the window and the assistant see it.
#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub show: String,
    pub season: i64,
    pub episode: i64,
    pub year: i64,
    pub duration_ms: i64,
    pub width: i64,
    pub height: i64,
    pub position_ms: i64,
    pub watched: bool,
    pub play_count: i64,
    pub last_played: Option<String>,
    pub favorite: bool,
    #[serde(skip)]
    pub path: String,
    pub folder: String,
    pub ext: String,
    #[serde(skip)]
    pub container: String,
    pub vcodec: String,
    pub acodec: String,
    pub subs: Vec<SubStream>,
    /// Where a streamed video comes from (`archive`, `peertube`, `commons`,
    /// `nasa`); empty for a file.
    pub source: String,
    pub source_id: String,
    pub remote_url: String,
    pub artwork_url: String,
    pub author: String,
    pub description: String,
    pub license: String,
    pub license_url: String,
    pub page_url: String,
    pub captions_url: String,
    pub mtime: i64,
    pub size: i64,
    pub added_at: String,
    pub external: bool,
}

impl Item {
    fn from_row(r: &[Value]) -> Self {
        let path = as_text(&r[1]);
        let mut title = as_text(&r[4]);
        // An episode named only "Show S01E02" keeps an empty title: the
        // window says "Episode 2" in the user's language.
        if title.is_empty() && as_text(&r[5]).is_empty() {
            title = Path::new(&path).file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
        }
        Item {
            id: as_text(&r[0]),
            path,
            folder: as_text(&r[2]),
            ext: as_text(&r[3]),
            title,
            show: as_text(&r[5]),
            season: as_int(&r[6]),
            episode: as_int(&r[7]),
            year: as_int(&r[8]),
            duration_ms: as_int(&r[9]),
            width: as_int(&r[10]),
            height: as_int(&r[11]),
            container: as_text(&r[12]),
            vcodec: as_text(&r[13]),
            acodec: as_text(&r[14]),
            subs: serde_json::from_str(&as_text(&r[15])).unwrap_or_default(),
            position_ms: as_int(&r[16]),
            watched: as_int(&r[17]) != 0,
            play_count: as_int(&r[18]),
            last_played: as_opt_text(&r[19]),
            favorite: as_int(&r[20]) != 0,
            source: as_text(&r[21]),
            source_id: as_text(&r[22]),
            remote_url: as_text(&r[23]),
            artwork_url: as_text(&r[24]),
            author: as_text(&r[25]),
            description: as_text(&r[26]),
            license: as_text(&r[27]),
            license_url: as_text(&r[28]),
            page_url: as_text(&r[29]),
            captions_url: as_text(&r[30]),
            mtime: as_int(&r[31]),
            size: as_int(&r[32]),
            added_at: as_text(&r[33]),
            external: as_int(&r[34]) != 0,
        }
    }

    pub fn is_stream(&self) -> bool {
        !self.source.is_empty()
    }

    /// How the file reaches the player (a stream always plays directly).
    pub fn plan(&self) -> Plan {
        if self.is_stream() {
            return Plan::Direct;
        }
        media::plan(&self.ext, &self.container, &self.vcodec, &self.acodec)
    }

    /// Where to resume, if anywhere.
    pub fn resume_ms(&self) -> i64 {
        if self.watched || self.position_ms < RESUME_MIN_MS {
            0
        } else {
            self.position_ms
        }
    }

    /// The window's view of the video.
    pub fn json(&self, home: &Path) -> Json {
        let mut v = serde_json::to_value(self).unwrap_or_else(|_| json!({}));
        v["stream_url"] = json!(format!("/api/videos/stream/{}", self.id));
        v["thumb_url"] = json!(if self.is_stream() {
            crate::discover::safe_https(&self.artwork_url).unwrap_or_default()
        } else {
            format!("/api/videos/thumb/{}?v={}", self.id, self.mtime)
        });
        v["plan"] = json!(self.plan());
        // A YouTube video plays in YouTube's embed player, not a `<video>`.
        if self.source == "youtube" {
            v["kind"] = json!("youtube");
            v["embed_url"] = json!(crate::discover::safe_https(&self.remote_url).unwrap_or_default());
        } else {
            v["kind"] = json!("video");
        }
        v["resume_ms"] = json!(self.resume_ms());
        if !self.is_stream() {
            v["display_folder"] = json!(paths::display_folder(home, Path::new(&self.folder)));
            v["sidecars"] = json!(sidecar_subs(Path::new(&self.path)));
        }
        v
    }

    /// Short form for the model.
    pub fn brief(&self) -> Json {
        let mut v = json!({ "id": self.id, "title": self.title });
        if !self.show.is_empty() {
            v["show"] = json!(self.show);
            v["season"] = json!(self.season);
            v["episode"] = json!(self.episode);
        }
        if self.year > 0 {
            v["year"] = json!(self.year);
        }
        if self.duration_ms > 0 {
            v["minutes"] = json!((self.duration_ms + 30_000) / 60_000);
        }
        if self.resume_ms() > 0 {
            v["resume_at_s"] = json!(self.resume_ms() / 1000);
        }
        if self.watched {
            v["watched"] = json!(true);
        }
        if !self.source.is_empty() {
            v["source"] = json!(self.source);
        }
        v
    }
}

/// Subtitle files next to a video: `film.srt`, `film.it.srt`, `film.eng.vtt`.
/// Each is `{ name, lang }`, `name` the file name in the video's folder.
pub fn sidecar_subs(video: &Path) -> Vec<Json> {
    let (Some(dir), Some(stem)) = (video.parent(), video.file_stem().and_then(|s| s.to_str())) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<Json> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let p = Path::new(&name);
            let ext = media::ext_of(p);
            if !media::SUB_EXTS.contains(&ext.as_str()) {
                return None;
            }
            let base = p.file_stem()?.to_str()?;
            let lang = if base == stem {
                String::new()
            } else {
                base.strip_prefix(stem)?.strip_prefix('.')?.to_string()
            };
            (lang.len() <= 12).then(|| json!({ "name": name, "lang": lang }))
        })
        .collect();
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    out.truncate(20);
    out
}

/* ── Folders and settings ────────────────────────────────────── */

pub fn setting(db: &Db, uid: &str, key: &str) -> Option<String> {
    db.query(
        "SELECT value FROM videos_settings WHERE user_id = ?1 AND key = ?2",
        &[Value::text(uid), Value::text(key)],
    )
    .ok()?
    .first()
    .map(|r| as_text(&r[0]))
}

pub fn set_setting(db: &Db, uid: &str, key: &str, value: &str) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO videos_settings (user_id, key, value) VALUES (?1, ?2, ?3) \
         ON CONFLICT(user_id, key) DO UPDATE SET value = excluded.value",
        &[Value::text(uid), Value::text(key), Value::text(value)],
    )?;
    Ok(())
}

/// The indexed folders: the user's own list once they edited it, otherwise
/// the defaults (`~/Videos`, the XDG videos directory) that exist.
pub fn folders(db: &Db, uid: &str, home: &Path) -> Vec<PathBuf> {
    if setting(db, uid, "folders_custom").as_deref() == Some("1") {
        return db
            .query("SELECT path FROM videos_folders WHERE user_id = ?1 ORDER BY path", &[Value::text(uid)])
            .unwrap_or_default()
            .iter()
            .map(|r| PathBuf::from(as_text(&r[0])))
            .filter(|p| paths::folder_allowed(home, p))
            .collect();
    }
    let defaults: Vec<PathBuf> = paths::default_folders(home);
    let existing: Vec<PathBuf> = defaults.iter().filter(|p| p.is_dir()).cloned().collect();
    if existing.is_empty() {
        defaults.into_iter().take(1).collect()
    } else {
        existing
    }
}

/// Replace the folder list (each entry inside the home or on removable media).
pub fn set_folders(db: &Db, uid: &str, home: &Path, raw: &[String]) -> Result<Vec<PathBuf>, AppError> {
    let mut resolved: Vec<PathBuf> = Vec::new();
    for r in raw.iter().take(32) {
        let p = paths::resolve_folder(home, r).map_err(AppError::BadRequest)?;
        if !resolved.contains(&p) {
            resolved.push(p);
        }
    }
    db.execute("DELETE FROM videos_folders WHERE user_id = ?1", &[Value::text(uid)])?;
    for p in &resolved {
        db.execute(
            "INSERT OR IGNORE INTO videos_folders (user_id, path) VALUES (?1, ?2)",
            &[Value::text(uid), Value::text(p.to_string_lossy())],
        )?;
    }
    // An empty list goes back to the default folders.
    set_setting(db, uid, "folders_custom", if resolved.is_empty() { "0" } else { "1" })?;
    let rows = db.query(
        "SELECT id, path FROM videos_items WHERE user_id = ?1 AND external = 0 AND source = ''",
        &[Value::text(uid)],
    )?;
    let kept = folders(db, uid, home);
    let gone: Vec<String> = rows
        .iter()
        .filter(|r| !kept.iter().any(|f| Path::new(&as_text(&r[1])).starts_with(f)))
        .map(|r| as_text(&r[0]))
        .collect();
    remove_items(db, uid, &gone)?;
    Ok(resolved)
}

pub fn folders_json(db: &Db, uid: &str, home: &Path) -> Json {
    let list: Vec<Json> = folders(db, uid, home)
        .iter()
        .map(|p| json!({ "path": p.to_string_lossy(), "display": paths::display_folder(home, p), "exists": p.is_dir() }))
        .collect();
    json!({ "folders": list, "custom": setting(db, uid, "folders_custom").as_deref() == Some("1") })
}

/* ── Scan ────────────────────────────────────────────────────── */

/// What the window shows while a scan runs and after it ended.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ScanStatus {
    pub running: bool,
    pub phase: String,
    pub total: usize,
    pub done: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub finished_at: Option<String>,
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

/// One video file found on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct FileInfo {
    pub path: PathBuf,
    pub size: i64,
    pub mtime: i64,
}

const MAX_FILES: usize = 100_000;
const MAX_DEPTH: usize = 32;
/// Files probed at the same time during a scan.
const PROBE_PARALLEL: usize = 4;

fn mtime_of(meta: &std::fs::Metadata) -> i64 {
    meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Every video file under `roots` (hidden folders skipped, symlinked folders
/// not followed).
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
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() {
                stack.push((path, depth + 1));
            } else if (ft.is_file() || ft.is_symlink()) && media::is_video_path(&path) {
                let Ok(meta) = std::fs::metadata(&path) else { continue };
                if !meta.is_file() {
                    continue;
                }
                out.push(FileInfo { path, size: meta.len() as i64, mtime: mtime_of(&meta) });
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// What a scan has to do, given the rows already indexed
/// (`path -> (id, size, mtime)`) and the files on disk.
#[derive(Debug, Default)]
pub struct ScanPlan {
    pub to_read: Vec<(Option<String>, FileInfo)>,
    pub removed: Vec<String>,
    pub unchanged: usize,
}

pub fn plan(existing: &HashMap<String, (String, i64, i64)>, files: &[FileInfo], full: bool) -> ScanPlan {
    let mut p = ScanPlan::default();
    let mut present: HashSet<String> = HashSet::new();
    for f in files {
        let key = f.path.to_string_lossy();
        match existing.get(key.as_ref()) {
            Some((id, size, mtime)) => {
                present.insert(key.to_string());
                if full || *size != f.size || *mtime != f.mtime {
                    p.to_read.push((Some(id.clone()), f.clone()));
                } else {
                    p.unchanged += 1;
                }
            }
            None => p.to_read.push((None, f.clone())),
        }
    }
    for (path, (id, _, _)) in existing {
        if !present.contains(path) {
            p.removed.push(id.clone());
        }
    }
    p.removed.sort();
    p
}

pub fn remove_items(db: &Db, uid: &str, ids: &[String]) -> Result<(), AppError> {
    for id in ids {
        let args = [Value::text(uid), Value::text(id)];
        db.execute("DELETE FROM videos_items WHERE user_id = ?1 AND id = ?2", &args)?;
        db.execute("DELETE FROM videos_favorites WHERE user_id = ?1 AND video_id = ?2", &args)?;
        db.execute(
            "DELETE FROM videos_list_items WHERE video_id = ?2 AND list_id IN (SELECT id FROM videos_lists WHERE user_id = ?1)",
            &args,
        )?;
    }
    if !ids.is_empty() {
        crate::store::compact_all_lists(db, uid)?;
    }
    Ok(())
}

/// Store one file as a row: its name read for show, episode and year, what
/// ffprobe found (when it is installed). Keeps the id, the position and the
/// history of a row that already existed.
pub fn upsert(db: &Db, uid: &str, id: Option<String>, file: &FileInfo, probe: Option<&media::Probe>) -> Result<String, AppError> {
    let name = media::parse_name(&file.path);
    let folder = file.path.parent().map(Path::to_path_buf).unwrap_or_default();
    let ext = media::ext_of(&file.path);
    let id = id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let p = probe.cloned().unwrap_or_default();
    db.execute(
        "INSERT INTO videos_items (id, user_id, path, folder, file_size, file_mtime, ext, title, show, season, episode, \
           year, duration_ms, width, height, container, vcodec, acodec, subs, probed) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20) \
         ON CONFLICT(user_id, path) DO UPDATE SET folder = excluded.folder, file_size = excluded.file_size, \
           file_mtime = excluded.file_mtime, ext = excluded.ext, title = excluded.title, show = excluded.show, \
           season = excluded.season, episode = excluded.episode, year = excluded.year, \
           duration_ms = excluded.duration_ms, width = excluded.width, height = excluded.height, \
           container = excluded.container, vcodec = excluded.vcodec, acodec = excluded.acodec, \
           subs = excluded.subs, probed = excluded.probed",
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(file.path.to_string_lossy()),
            Value::text(folder.to_string_lossy()),
            Value::Int(file.size),
            Value::Int(file.mtime),
            Value::text(ext),
            Value::text(&name.title),
            Value::text(&name.show),
            Value::Int(name.season),
            Value::Int(name.episode),
            Value::Int(name.year),
            Value::Int(p.duration_ms),
            Value::Int(p.width),
            Value::Int(p.height),
            Value::text(&p.container),
            Value::text(&p.vcodec),
            Value::text(&p.acodec),
            Value::text(serde_json::to_string(&p.subs).unwrap_or_else(|_| "[]".into())),
            Value::Int(i64::from(probe.is_some())),
        ],
    )?;
    Ok(id)
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct ScanReport {
    pub total: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub unchanged: usize,
}

pub fn now_secs() -> String {
    std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0).to_string()
}

/// Probe files a few at a time.
async fn probe_all(files: Vec<PathBuf>) -> Vec<Option<media::Probe>> {
    let mut out = Vec::with_capacity(files.len());
    for chunk in files.chunks(PROBE_PARALLEL) {
        let mut set = tokio::task::JoinSet::new();
        for (i, f) in chunk.iter().cloned().enumerate() {
            set.spawn(async move { (i, media::probe(&f).await) });
        }
        let mut got: Vec<(usize, Option<media::Probe>)> = Vec::new();
        while let Some(r) = set.join_next().await {
            if let Ok(x) = r {
                got.push(x);
            }
        }
        got.sort_by_key(|(i, _)| *i);
        let mut slots: Vec<Option<media::Probe>> = vec![None; chunk.len()];
        for (i, p) in got {
            slots[i] = p;
        }
        out.extend(slots);
    }
    out
}

/// Bring the index in step with the folders. Incremental: only new files and
/// files whose size or modification time changed are probed again (`full`
/// probes everything). The caller claims the slot with [`begin_scan`] first.
pub async fn scan(db: &Db, uid: &str, home: &Path, full: bool) -> Result<ScanReport, AppError> {
    let result = scan_inner(db, uid, home, full).await;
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

async fn scan_inner(db: &Db, uid: &str, home: &Path, full: bool) -> Result<ScanReport, AppError> {
    let roots = folders(db, uid, home);
    let walk_roots = roots.clone();
    let files = tokio::task::spawn_blocking(move || walk(&walk_roots))
        .await
        .map_err(|e| AppError::Internal(format!("scan: {e}")))?;
    let rows = db.query(
        "SELECT path, id, file_size, file_mtime, external FROM videos_items WHERE user_id = ?1 AND source = ''",
        &[Value::text(uid)],
    )?;
    let existing: HashMap<String, (String, i64, i64)> =
        rows.iter().map(|r| (as_text(&r[0]), (as_text(&r[1]), as_int(&r[2]), as_int(&r[3])))).collect();
    let external: HashMap<String, String> =
        rows.iter().filter(|r| as_int(&r[4]) != 0).map(|r| (as_text(&r[1]), as_text(&r[0]))).collect();
    let mut plan = plan(&existing, &files, full);
    plan.removed.retain(|id| external.get(id).is_none_or(|path| !Path::new(path).is_file()));
    let on_disk: HashSet<String> = files.iter().map(|f| f.path.to_string_lossy().into_owned()).collect();
    for (id, path) in &external {
        if on_disk.contains(path) {
            db.execute("UPDATE videos_items SET external = 0 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id)])?;
        }
    }
    let mut rep = ScanReport { total: files.len(), unchanged: plan.unchanged, ..Default::default() };
    update_status(uid, |s| {
        s.phase = "reading".into();
        s.total = plan.to_read.len();
    });
    let mut done = 0usize;
    for chunk in plan.to_read.chunks(16) {
        let probes = probe_all(chunk.iter().map(|(_, f)| f.path.clone()).collect()).await;
        db.execute("BEGIN", &[])?;
        for ((id, file), probe) in chunk.iter().zip(probes.iter()) {
            let is_new = id.is_none();
            if upsert(db, uid, id.clone(), file, probe.as_ref()).is_ok() {
                if is_new {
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
    }
    remove_items(db, uid, &plan.removed)?;
    rep.removed = plan.removed.len();
    let removed = rep.removed;
    update_status(uid, |s| s.removed = removed);
    set_setting(db, uid, "last_scan", &now_secs())?;
    Ok(rep)
}

/* ── Opening files from elsewhere ───────────────────────────── */

const MAX_OPEN: usize = 500;

fn open_allowed(home: &Path, roots: &[PathBuf], path: &Path) -> bool {
    let allowed = |p: &Path| {
        paths::folder_allowed(home, p)
            || std::fs::canonicalize(home).is_ok_and(|h| p.starts_with(h))
            || roots.iter().any(|r| p.starts_with(r) || std::fs::canonicalize(r).is_ok_and(|c| p.starts_with(c)))
    };
    if !allowed(path) {
        return false;
    }
    match std::fs::canonicalize(path) {
        Ok(real) => allowed(&real),
        Err(_) => true,
    }
}

fn scanned_by_library(roots: &[PathBuf], path: &Path) -> bool {
    roots.iter().any(|r| {
        path.strip_prefix(r).is_ok_and(|rest| !rest.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')))
    })
}

fn file_info(path: &Path) -> Option<FileInfo> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some(FileInfo { path: path.to_path_buf(), size: meta.len() as i64, mtime: mtime_of(&meta) })
}

/// Files handed over from the Files app (home-relative, `~/...` or absolute;
/// a folder stands for the videos under it) as playable rows. A file outside
/// the library folders is flagged `external`: playable by id, absent from the
/// library views. Returns the rows in the order given and how many entries
/// were skipped.
pub async fn open_paths(db: &Db, uid: &str, home: &Path, raw: &[String]) -> Result<(Vec<Item>, usize), AppError> {
    let raw: Vec<&str> = raw.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    if raw.is_empty() {
        return Err(AppError::BadRequest("no path".into()));
    }
    let roots = folders(db, uid, home);
    let single = raw.len() == 1;
    let mut files: Vec<FileInfo> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut skipped = 0usize;
    for r in raw.iter().take(MAX_OPEN) {
        let path = paths::resolve_folder(home, r).map_err(AppError::BadRequest)?;
        if !open_allowed(home, &roots, &path) {
            return Err(AppError::BadRequest(format!("{} is outside your home and removable media", path.display())));
        }
        if path.is_dir() {
            let dir = path.clone();
            let found = tokio::task::spawn_blocking(move || walk(&[dir])).await.map_err(|e| AppError::Internal(format!("open: {e}")))?;
            if found.is_empty() && single {
                return Err(AppError::NotFound("no videos in this folder".into()));
            }
            for f in found {
                if open_allowed(home, &roots, &f.path) && seen.insert(f.path.clone()) {
                    files.push(f);
                }
            }
            continue;
        }
        let Some(info) = file_info(&path) else {
            if single {
                return Err(AppError::NotFound("file not found".into()));
            }
            skipped += 1;
            continue;
        };
        if !media::is_video_path(&path) {
            if single {
                return Err(AppError::BadRequest("not a video file".into()));
            }
            skipped += 1;
            continue;
        }
        if seen.insert(path) {
            files.push(info);
        }
    }
    files.truncate(MAX_OPEN);
    let mut ordered: Vec<String> = Vec::with_capacity(files.len());
    for f in &files {
        let rows = db.query(
            "SELECT id, file_size, file_mtime FROM videos_items WHERE user_id = ?1 AND path = ?2",
            &[Value::text(uid), Value::text(f.path.to_string_lossy())],
        )?;
        let id = match rows.first() {
            Some(r) if as_int(&r[1]) == f.size && as_int(&r[2]) == f.mtime => as_text(&r[0]),
            other => {
                let known = other.map(|r| as_text(&r[0]));
                let is_new = known.is_none();
                let probe = media::probe(&f.path).await;
                let id = upsert(db, uid, known, f, probe.as_ref())?;
                if is_new && !scanned_by_library(&roots, &f.path) {
                    db.execute("UPDATE videos_items SET external = 1 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(&id)])?;
                }
                id
            }
        };
        ordered.push(id);
    }
    let items = by_ids(db, uid, &ordered)?;
    if items.is_empty() {
        return Err(AppError::NotFound("no videos found".into()));
    }
    Ok((items, skipped))
}

/* ── Queries ─────────────────────────────────────────────────── */

/// Filters for a listing. Empty fields do not filter.
#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(default)]
pub struct Filter {
    pub q: Option<String>,
    /// `all` (default), `continue`, `recent`, `films`, `unwatched`, `favorites`, `added`.
    pub view: Option<String>,
    pub show: Option<String>,
    pub season: Option<i64>,
    pub folder: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

fn like(s: &str) -> String {
    let escaped = s.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{escaped}%")
}

pub fn list(db: &Db, uid: &str, f: &Filter) -> Result<Vec<Item>, AppError> {
    let view = f.view.as_deref().unwrap_or("all");
    let mut sql = format!("SELECT {ITEM_COLS} {ITEM_FROM} WHERE t.user_id = ?1");
    let mut args: Vec<Value> = vec![Value::text(uid)];
    // Favourites, recently watched and continue watching take every row
    // (Discover videos and opened files too); the rest only the library.
    if !matches!(view, "favorites" | "recent" | "continue") {
        sql.push_str(&format!(" AND {IN_LIBRARY}"));
    }
    let mut push = |clause: &str, v: Value, args: &mut Vec<Value>| {
        args.push(v);
        sql.push_str(&clause.replace("?N", &format!("?{}", args.len())));
    };
    if let Some(q) = f.q.as_deref().filter(|q| !q.trim().is_empty()) {
        push(
            " AND (t.title LIKE ?N ESCAPE '\\' OR t.show LIKE ?N ESCAPE '\\' OR t.path LIKE ?N ESCAPE '\\' OR t.author LIKE ?N ESCAPE '\\')",
            Value::text(like(q)),
            &mut args,
        );
    }
    if let Some(show) = f.show.as_deref().filter(|s| !s.is_empty()) {
        push(" AND t.show = ?N", Value::text(show), &mut args);
    }
    if let Some(season) = f.season {
        push(" AND t.season = ?N", Value::Int(season), &mut args);
    }
    if let Some(folder) = f.folder.as_deref().filter(|s| !s.is_empty()) {
        push(" AND t.folder = ?N", Value::text(folder), &mut args);
    }
    let order = match view {
        "continue" => {
            sql.push_str(&format!(" AND t.watched = 0 AND t.position_ms >= {RESUME_MIN_MS} AND t.last_played IS NOT NULL"));
            "t.last_played DESC".to_string()
        }
        "recent" => {
            sql.push_str(" AND t.last_played IS NOT NULL");
            "t.last_played DESC".to_string()
        }
        "films" => {
            sql.push_str(" AND t.show = ''");
            "t.title COLLATE NOCASE, t.year".to_string()
        }
        "unwatched" => {
            sql.push_str(" AND t.watched = 0");
            "t.added_at DESC, t.title COLLATE NOCASE".to_string()
        }
        "favorites" => {
            sql.push_str(" AND f.video_id IS NOT NULL");
            "f.added_at DESC".to_string()
        }
        "added" => "t.added_at DESC, t.title COLLATE NOCASE".to_string(),
        _ if f.show.is_some() => EPISODE_ORDER.to_string(),
        _ if f.folder.is_some() => "t.show, t.season, t.episode, t.title COLLATE NOCASE, t.path".to_string(),
        _ => "t.title COLLATE NOCASE, t.path".to_string(),
    };
    let limit = f.limit.unwrap_or(500).clamp(1, 5000);
    let offset = f.offset.unwrap_or(0).max(0);
    sql.push_str(&format!(" ORDER BY {order} LIMIT {limit} OFFSET {offset}"));
    Ok(db.query(&sql, &args)?.iter().map(|r| Item::from_row(r)).collect())
}

pub fn item(db: &Db, uid: &str, id: &str) -> Result<Option<Item>, AppError> {
    let rows = db.query(
        &format!("SELECT {ITEM_COLS} {ITEM_FROM} WHERE t.user_id = ?1 AND t.id = ?2"),
        &[Value::text(uid), Value::text(id)],
    )?;
    Ok(rows.first().map(|r| Item::from_row(r)))
}

/// Rows by id, in the given order (unknown ids dropped).
pub fn by_ids(db: &Db, uid: &str, ids: &[String]) -> Result<Vec<Item>, AppError> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids.iter().take(5000) {
        if let Some(it) = item(db, uid, id)? {
            out.push(it);
        }
    }
    Ok(out)
}

/// The shows: name, episode and season counts, how many are watched, the
/// first episode (its thumbnail stands for the show) and the next one to
/// watch.
pub fn shows(db: &Db, uid: &str, q: Option<&str>) -> Result<Json, AppError> {
    let mut sql = format!(
        "SELECT t.show, COUNT(*), COUNT(DISTINCT t.season), SUM(t.watched), MAX(COALESCE(t.last_played, '')), MAX(t.added_at) \
         FROM videos_items t WHERE t.user_id = ?1 AND {IN_LIBRARY} AND t.show <> ''"
    );
    let mut args = vec![Value::text(uid)];
    if let Some(q) = q.filter(|q| !q.trim().is_empty()) {
        args.push(Value::text(like(q)));
        sql.push_str(" AND t.show LIKE ?2 ESCAPE '\\'");
    }
    sql.push_str(" GROUP BY t.show ORDER BY t.show COLLATE NOCASE LIMIT 2000");
    let rows = db.query(&sql, &args)?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let name = as_text(&r[0]);
        let eps = list(db, uid, &Filter { show: Some(name.clone()), limit: Some(2000), ..Default::default() })?;
        let first = eps.first();
        let next = next_episode(&eps);
        out.push(json!({
            "name": name,
            "episodes": as_int(&r[1]),
            "seasons": as_int(&r[2]),
            "watched": as_int(&r[3]),
            "last_played": Some(as_text(&r[4])).filter(|s| !s.is_empty()),
            "thumb_url": first.map(|e| format!("/api/videos/thumb/{}?v={}", e.id, e.mtime)),
            "next_id": next.map(|e| e.id.clone()),
        }));
    }
    Ok(Json::Array(out))
}

/// The episode to watch next: the one started and not finished, else the
/// first not watched after the last watched one, else the first.
pub fn next_episode(eps: &[Item]) -> Option<&Item> {
    if let Some(started) = eps
        .iter()
        .filter(|e| e.resume_ms() > 0)
        .max_by(|a, b| a.last_played.cmp(&b.last_played))
    {
        return Some(started);
    }
    let last_watched = eps.iter().rposition(|e| e.watched);
    match last_watched {
        Some(i) => eps.get(i + 1..).and_then(|rest| rest.iter().find(|e| !e.watched)).or_else(|| eps.first()),
        None => eps.first(),
    }
}

/// A folder's sub-folders and videos (the roots when `path` is empty).
pub fn folder_view(db: &Db, uid: &str, home: &Path, path: Option<&str>) -> Result<Json, AppError> {
    let roots = folders(db, uid, home);
    let root_json = |p: &Path| json!({ "path": p.to_string_lossy(), "name": paths::display_folder(home, p) });
    let Some(path) = path.map(str::trim).filter(|p| !p.is_empty()) else {
        return Ok(json!({ "path": null, "parent": null, "folders": roots.iter().map(|p| root_json(p)).collect::<Vec<_>>(), "videos": [] }));
    };
    let dir = PathBuf::from(path);
    if !roots.iter().any(|r| dir.starts_with(r)) {
        return Err(AppError::BadRequest("not a library folder".into()));
    }
    let prefix = format!("{}/", dir.to_string_lossy().trim_end_matches('/'));
    let rows = db.query(
        &format!(
            "SELECT t.folder, COUNT(*) FROM videos_items t WHERE t.user_id = ?1 AND {IN_LIBRARY} \
             AND substr(t.folder, 1, length(?2)) = ?2 GROUP BY t.folder"
        ),
        &[Value::text(uid), Value::text(&prefix)],
    )?;
    let mut subs: HashMap<String, i64> = HashMap::new();
    for r in &rows {
        let folder = as_text(&r[0]);
        let first = folder[prefix.len()..].split('/').next().unwrap_or("");
        if !first.is_empty() {
            *subs.entry(first.to_string()).or_default() += as_int(&r[1]);
        }
    }
    let mut subs: Vec<(String, i64)> = subs.into_iter().collect();
    subs.sort_by_key(|(n, _)| n.to_lowercase());
    let videos = list(db, uid, &Filter { folder: Some(dir.to_string_lossy().into_owned()), limit: Some(5000), ..Default::default() })?;
    let parent = if roots.contains(&dir) { None } else { dir.parent().map(|p| p.to_string_lossy().into_owned()) };
    Ok(json!({
        "path": dir.to_string_lossy(),
        "name": dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        "display": paths::display_folder(home, &dir),
        "parent": parent,
        "folders": subs.iter().map(|(n, c)| json!({ "path": format!("{prefix}{n}"), "name": n, "videos": c })).collect::<Vec<_>>(),
        "videos": videos.iter().map(|v| v.json(home)).collect::<Vec<_>>(),
    }))
}

/// Every video in `dir` and below it, in folder then episode order.
pub fn under(db: &Db, uid: &str, dir: &Path) -> Result<Vec<Item>, AppError> {
    let base = dir.to_string_lossy().trim_end_matches('/').to_string();
    let prefix = format!("{base}/");
    let rows = db.query(
        &format!(
            "SELECT {ITEM_COLS} {ITEM_FROM} WHERE t.user_id = ?1 AND {IN_LIBRARY} \
             AND (t.folder = ?2 OR substr(t.folder, 1, length(?3)) = ?3) \
             ORDER BY t.folder, t.show, {EPISODE_ORDER} LIMIT 5000"
        ),
        &[Value::text(uid), Value::text(&base), Value::text(&prefix)],
    )?;
    Ok(rows.iter().map(|r| Item::from_row(r)).collect())
}

/// Counts for the window and the assistant.
pub fn summary(db: &Db, uid: &str) -> Result<Json, AppError> {
    let rows = db.query(
        &format!(
            "SELECT COUNT(*), COUNT(DISTINCT NULLIF(t.show, '')), SUM(CASE WHEN t.show = '' THEN 1 ELSE 0 END), \
             COALESCE(SUM(t.duration_ms), 0), SUM(t.watched) FROM videos_items t WHERE t.user_id = ?1 AND {IN_LIBRARY}"
        ),
        &[Value::text(uid)],
    )?;
    let r = rows.first().cloned().unwrap_or_default();
    let get = |i: usize| r.get(i).map(as_int).unwrap_or(0);
    Ok(json!({ "videos": get(0), "shows": get(1), "films": get(2), "duration_ms": get(3), "watched": get(4) }))
}

pub fn search(db: &Db, uid: &str, home: &Path, q: &str, limit: i64) -> Result<Json, AppError> {
    let videos = list(db, uid, &Filter { q: Some(q.into()), limit: Some(limit), ..Default::default() })?;
    let shows = shows(db, uid, Some(q))?;
    Ok(json!({
        "videos": videos.iter().map(|v| v.json(home)).collect::<Vec<_>>(),
        "shows": shows,
    }))
}

/* ── Watching ────────────────────────────────────────────────── */

/// Where the user is in a video. Near the end it counts as watched and the
/// position goes back to the start, so the next play begins from the top.
pub fn progress(db: &Db, uid: &str, id: &str, position_ms: i64, duration_ms: i64) -> Result<bool, AppError> {
    let it = item(db, uid, id)?.ok_or_else(|| AppError::NotFound("video not found".into()))?;
    let duration = if duration_ms > 0 { duration_ms } else { it.duration_ms };
    let position = position_ms.max(0);
    let finished = duration > 0 && (position as f64) >= (duration as f64) * WATCHED_FRACTION;
    let args = [Value::text(uid), Value::text(id)];
    if finished {
        db.execute("UPDATE videos_items SET watched = 1, position_ms = 0 WHERE user_id = ?1 AND id = ?2", &args)?;
    } else {
        db.execute(
            "UPDATE videos_items SET position_ms = ?3 WHERE user_id = ?1 AND id = ?2",
            &[Value::text(uid), Value::text(id), Value::Int(position)],
        )?;
    }
    if it.duration_ms == 0 && duration_ms > 0 {
        db.execute(
            "UPDATE videos_items SET duration_ms = ?3 WHERE user_id = ?1 AND id = ?2",
            &[Value::text(uid), Value::text(id), Value::Int(duration_ms)],
        )?;
    }
    Ok(finished)
}

/// A play started: counted, and the video becomes the most recent.
pub fn played(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    db.execute(
        "UPDATE videos_items SET play_count = play_count + 1, last_played = datetime('now') WHERE user_id = ?1 AND id = ?2",
        &[Value::text(uid), Value::text(id)],
    )?;
    Ok(())
}

pub fn set_watched(db: &Db, uid: &str, ids: &[String], on: bool) -> Result<(), AppError> {
    for id in ids {
        db.execute(
            "UPDATE videos_items SET watched = ?3, position_ms = 0 WHERE user_id = ?1 AND id = ?2",
            &[Value::text(uid), Value::text(id), Value::Int(i64::from(on))],
        )?;
    }
    Ok(())
}

pub fn set_favorite(db: &Db, uid: &str, ids: &[String], on: bool) -> Result<(), AppError> {
    for id in ids {
        let args = [Value::text(uid), Value::text(id)];
        if on {
            db.execute("INSERT OR IGNORE INTO videos_favorites (user_id, video_id) VALUES (?1, ?2)", &args)?;
        } else {
            db.execute("DELETE FROM videos_favorites WHERE user_id = ?1 AND video_id = ?2", &args)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fi(p: &str, size: i64, mtime: i64) -> FileInfo {
        FileInfo { path: PathBuf::from(p), size, mtime }
    }

    #[test]
    fn a_scan_plan_reads_only_what_changed() {
        let mut existing = HashMap::new();
        existing.insert("/v/a.mp4".to_string(), ("A".to_string(), 10, 1));
        existing.insert("/v/b.mp4".to_string(), ("B".to_string(), 10, 1));
        existing.insert("/v/gone.mp4".to_string(), ("G".to_string(), 10, 1));
        let files = vec![fi("/v/a.mp4", 10, 1), fi("/v/b.mp4", 11, 1), fi("/v/new.mkv", 5, 1)];
        let p = plan(&existing, &files, false);
        assert_eq!(p.unchanged, 1);
        assert_eq!(p.to_read.len(), 2);
        assert_eq!(p.removed, vec!["G".to_string()]);
        assert_eq!(plan(&existing, &files, true).to_read.len(), 3);
    }

    #[test]
    fn walk_finds_videos_and_skips_hidden_folders() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Show/Season 1")).unwrap();
        std::fs::create_dir_all(dir.path().join(".hidden")).unwrap();
        std::fs::write(dir.path().join("Show/Season 1/S01E01.mkv"), b"x").unwrap();
        std::fs::write(dir.path().join("film.mp4"), b"x").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.path().join(".hidden/secret.mp4"), b"x").unwrap();
        let found = walk(&[dir.path().to_path_buf()]);
        let names: Vec<String> = found.iter().map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["S01E01.mkv", "film.mp4"]);
    }

    #[test]
    fn sidecar_subtitles_are_found_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("Film.mkv");
        for f in ["Film.mkv", "Film.srt", "Film.it.srt", "Film.eng.vtt", "Other.srt", "Film.txt"] {
            std::fs::write(dir.path().join(f), b"x").unwrap();
        }
        let subs = sidecar_subs(&video);
        let langs: Vec<&str> = subs.iter().map(|s| s["lang"].as_str().unwrap()).collect();
        assert_eq!(langs, vec!["eng", "it", ""]);
    }

    fn ep(id: &str, watched: bool, position_ms: i64, last: Option<&str>) -> Item {
        Item {
            id: id.into(),
            title: id.into(),
            show: "S".into(),
            season: 1,
            episode: 0,
            year: 0,
            duration_ms: 1_000_000,
            width: 0,
            height: 0,
            position_ms,
            watched,
            play_count: 0,
            last_played: last.map(str::to_string),
            favorite: false,
            path: String::new(),
            folder: String::new(),
            ext: "mp4".into(),
            container: String::new(),
            vcodec: String::new(),
            acodec: String::new(),
            subs: Vec::new(),
            source: String::new(),
            source_id: String::new(),
            remote_url: String::new(),
            artwork_url: String::new(),
            author: String::new(),
            description: String::new(),
            license: String::new(),
            license_url: String::new(),
            page_url: String::new(),
            captions_url: String::new(),
            mtime: 0,
            size: 0,
            added_at: String::new(),
            external: false,
        }
    }

    #[test]
    fn the_next_episode_follows_what_was_watched() {
        let eps = vec![ep("1", true, 0, Some("a")), ep("2", true, 0, Some("b")), ep("3", false, 0, None), ep("4", false, 0, None)];
        assert_eq!(next_episode(&eps).unwrap().id, "3");
        let eps = vec![ep("1", true, 0, Some("a")), ep("2", false, 120_000, Some("c")), ep("3", false, 0, None)];
        assert_eq!(next_episode(&eps).unwrap().id, "2");
        let eps = vec![ep("1", false, 0, None), ep("2", false, 0, None)];
        assert_eq!(next_episode(&eps).unwrap().id, "1");
        assert!(next_episode(&[]).is_none());
        assert_eq!(ep("x", false, 10_000, None).resume_ms(), 0);
        assert_eq!(ep("x", false, 100_000, None).resume_ms(), 100_000);
        assert_eq!(ep("x", true, 100_000, None).resume_ms(), 0);
    }
}
