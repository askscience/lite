//! The local music library: which folders are indexed, the incremental scan
//! that keeps `music_tracks` in step with the files, and the read queries the
//! window and the assistant browse with (artists, albums, songs, genres,
//! folders, search, favourites, recently played).
//!
//! Display values prefer the file's own tags and fall back to what the online
//! lookup found (`mb_*`), then to a guess from the file name: a file with no
//! tags still reads as "Artist - Title" when its name says so.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde::Serialize;
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_opt_text, as_text};

use crate::{covers, paths, tags};

/* ── Display expressions ─────────────────────────────────────── */

pub const D_TITLE: &str = "COALESCE(NULLIF(t.title,''), NULLIF(t.mb_title,''), '')";
pub const D_ARTIST: &str = "COALESCE(NULLIF(t.artist,''), NULLIF(t.mb_artist,''), '')";
pub const D_ALBUM: &str = "COALESCE(NULLIF(t.album,''), NULLIF(t.mb_album,''), '')";
pub const D_ALBUM_ARTIST: &str =
    "COALESCE(NULLIF(t.album_artist,''), NULLIF(t.artist,''), NULLIF(t.mb_artist,''), '')";
pub const D_YEAR: &str = "(CASE WHEN t.year > 0 THEN t.year ELSE t.mb_year END)";
pub const D_COVER: &str = "COALESCE(NULLIF(t.cover,''), NULLIF(t.mb_cover,''), '')";

fn track_cols() -> String {
    format!(
        "t.id, t.path, t.folder, t.ext, {D_TITLE}, {D_ARTIST}, {D_ALBUM}, {D_ALBUM_ARTIST}, t.genre, \
         {D_YEAR}, t.track_no, t.disc_no, t.duration_ms, {D_COVER}, t.play_count, t.last_played, \
         CASE WHEN f.track_id IS NULL THEN 0 ELSE 1 END, \
         t.mb_title, t.mb_artist, t.mb_album, t.mb_year, t.title, t.artist, t.album, t.year, t.bitrate, \
         t.source, t.source_id, t.remote_url, t.artwork_url, t.license, t.license_url, t.page_url, t.downloadable"
    )
}

const TRACK_FROM: &str = "FROM music_tracks t \
     LEFT JOIN music_favorites f ON f.user_id = t.user_id AND f.track_id = t.id";

/// Library rows only: files opened from outside the library folders
/// (`external = 1`) are playable by id but stay out of the library views.
const IN_LIBRARY: &str = "t.external = 0";

/// Album order: disc, track number, title, file name.
const ALBUM_ORDER: &str = "t.disc_no, t.track_no, t.title COLLATE NOCASE, t.path";

/// One track as the window and the assistant see it.
#[derive(Debug, Clone, Serialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: i64,
    pub track_no: i64,
    pub disc_no: i64,
    pub duration_ms: i64,
    pub cover: String,
    pub play_count: i64,
    pub last_played: Option<String>,
    pub favorite: bool,
    pub path: String,
    pub folder: String,
    pub ext: String,
    pub bitrate: i64,
    /// What the online lookup found where the file's own tags differ or are
    /// empty: offered as "save to the file", never written on its own.
    pub found: Option<Json>,
    /// Where a streamed track comes from (`audius`, `archive`, `jamendo`);
    /// empty for a file. See [`crate::discover`].
    pub source: String,
    pub source_id: String,
    pub remote_url: String,
    pub artwork_url: String,
    pub license: String,
    pub license_url: String,
    pub page_url: String,
    pub downloadable: bool,
}

impl Track {
    fn from_row(r: &[Value]) -> Self {
        let path = as_text(&r[1]);
        let source = as_text(&r[26]);
        let (guess_artist, guess_title) = if source.is_empty() {
            tags::guess_from_filename(Path::new(&path))
        } else {
            (None, String::new())
        };
        let mut title = as_text(&r[4]);
        if title.is_empty() {
            title = guess_title;
        }
        let mut artist = as_text(&r[5]);
        if artist.is_empty() {
            artist = guess_artist.unwrap_or_default();
        }
        let mut album_artist = as_text(&r[7]);
        if album_artist.is_empty() {
            album_artist = artist.clone();
        }
        let (mb_title, mb_artist, mb_album, mb_year) =
            (as_text(&r[17]), as_text(&r[18]), as_text(&r[19]), as_int(&r[20]));
        let (tag_title, tag_artist, tag_album, tag_year) =
            (as_text(&r[21]), as_text(&r[22]), as_text(&r[23]), as_int(&r[24]));
        let mut found = serde_json::Map::new();
        if !mb_title.is_empty() && mb_title != tag_title {
            found.insert("title".into(), json!(mb_title));
        }
        if !mb_artist.is_empty() && mb_artist != tag_artist {
            found.insert("artist".into(), json!(mb_artist));
        }
        if !mb_album.is_empty() && mb_album != tag_album {
            found.insert("album".into(), json!(mb_album));
        }
        if mb_year > 0 && mb_year != tag_year {
            found.insert("year".into(), json!(mb_year));
        }
        Track {
            id: as_text(&r[0]),
            title,
            artist,
            album: as_text(&r[6]),
            album_artist,
            genre: as_text(&r[8]),
            year: as_int(&r[9]),
            track_no: as_int(&r[10]),
            disc_no: as_int(&r[11]),
            duration_ms: as_int(&r[12]),
            cover: as_text(&r[13]),
            play_count: as_int(&r[14]),
            last_played: as_opt_text(&r[15]),
            favorite: as_int(&r[16]) != 0,
            folder: as_text(&r[2]),
            ext: as_text(&r[3]),
            path,
            bitrate: as_int(&r[25]),
            found: if found.is_empty() { None } else { Some(Json::Object(found)) },
            source,
            source_id: as_text(&r[27]),
            remote_url: as_text(&r[28]),
            artwork_url: as_text(&r[29]),
            license: as_text(&r[30]),
            license_url: as_text(&r[31]),
            page_url: as_text(&r[32]),
            downloadable: as_int(&r[33]) != 0,
        }
    }

    /// Whether this row is a streamed Discover track rather than a file.
    pub fn is_stream(&self) -> bool {
        !self.source.is_empty()
    }

    /// Full JSON for the window (stream and cover URLs included).
    pub fn json(&self, home: &Path) -> Json {
        if self.is_stream() {
            return self.stream_json();
        }
        json!({
            "id": self.id,
            "title": self.title,
            "artist": self.artist,
            "album": self.album,
            "album_artist": self.album_artist,
            "genre": self.genre,
            "year": self.year,
            "track_no": self.track_no,
            "disc_no": self.disc_no,
            "duration_ms": self.duration_ms,
            "cover_url": cover_url(&self.cover),
            "play_count": self.play_count,
            "last_played": self.last_played,
            "favorite": self.favorite,
            "path": paths::display_folder(home, Path::new(&self.path)),
            "folder": self.folder,
            "folder_display": paths::display_folder(home, Path::new(&self.folder)),
            "ext": self.ext,
            "bitrate": self.bitrate,
            "stream_url": format!("/api/music/stream/{}", self.id),
            "found": self.found,
        })
    }

    /// A streamed track for the window: it plays from the source's own URL
    /// (the shell's `media-src` admits `https:`), its cover is the source's
    /// artwork, and it carries the licence the source gives it.
    fn stream_json(&self) -> Json {
        json!({
            "id": self.id,
            "title": self.title,
            "artist": self.artist,
            "album": self.album,
            "album_artist": self.album_artist,
            "genre": self.genre,
            "year": self.year,
            "track_no": self.track_no,
            "disc_no": self.disc_no,
            "duration_ms": self.duration_ms,
            "cover_url": crate::discover::safe_https(&self.artwork_url),
            "play_count": self.play_count,
            "last_played": self.last_played,
            "favorite": self.favorite,
            "path": "",
            "folder": "",
            "folder_display": "",
            "ext": self.ext,
            "bitrate": self.bitrate,
            "stream_url": crate::discover::safe_https(&self.remote_url)
                .unwrap_or_else(|| format!("/api/music/stream/{}", self.id)),
            "found": Json::Null,
            "source": self.source,
            "discover_id": crate::discover::track_id_for(&self.source, &self.source_id),
            "license": self.license,
            "license_url": crate::discover::safe_https_or_http(&self.license_url),
            "page_url": crate::discover::safe_https(&self.page_url),
            "downloadable": self.downloadable,
        })
    }

    /// The compact form the model reads.
    pub fn brief(&self) -> Json {
        if self.is_stream() {
            return json!({
                "id": self.id,
                "title": self.title,
                "artist": self.artist,
                "album": self.album,
                "duration_s": self.duration_ms / 1000,
                "favorite": self.favorite,
                "source": self.source,
                "license": self.license,
            });
        }
        json!({
            "id": self.id,
            "title": self.title,
            "artist": self.artist,
            "album": self.album,
            "year": self.year,
            "duration_s": self.duration_ms / 1000,
            "favorite": self.favorite,
        })
    }
}

pub fn cover_url(key: &str) -> Option<String> {
    if covers::valid_key(key) {
        Some(format!("/api/music/cover/{key}"))
    } else {
        None
    }
}

/* ── Folders and settings ────────────────────────────────────── */

pub fn setting(db: &Db, uid: &str, key: &str) -> Option<String> {
    db.query(
        "SELECT value FROM music_settings WHERE user_id = ?1 AND key = ?2",
        &[Value::text(uid), Value::text(key)],
    )
    .ok()?
    .first()
    .map(|r| as_text(&r[0]))
}

pub fn set_setting(db: &Db, uid: &str, key: &str, value: &str) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO music_settings (user_id, key, value) VALUES (?1, ?2, ?3) \
         ON CONFLICT(user_id, key) DO UPDATE SET value = excluded.value",
        &[Value::text(uid), Value::text(key), Value::text(value)],
    )?;
    Ok(())
}

/// Online lookups of missing tags and covers (on unless turned off).
pub fn online_lookup(db: &Db, uid: &str) -> bool {
    setting(db, uid, "online_lookup").as_deref() != Some("0")
}

/// The indexed folders: the user's own list once they edited it, otherwise
/// the defaults (`~/Music`, the XDG music directory) that exist.
pub fn folders(db: &Db, uid: &str, home: &Path) -> Vec<PathBuf> {
    if setting(db, uid, "folders_custom").as_deref() == Some("1") {
        return db
            .query(
                "SELECT path FROM music_folders WHERE user_id = ?1 ORDER BY path",
                &[Value::text(uid)],
            )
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

/// Replace the folder list. Each entry is resolved against the home and must
/// stay inside it (or on removable media).
pub fn set_folders(db: &Db, uid: &str, home: &Path, raw: &[String]) -> Result<Vec<PathBuf>, AppError> {
    let mut resolved: Vec<PathBuf> = Vec::new();
    for r in raw.iter().take(32) {
        let p = paths::resolve_folder(home, r).map_err(AppError::BadRequest)?;
        if !resolved.contains(&p) {
            resolved.push(p);
        }
    }
    db.execute("DELETE FROM music_folders WHERE user_id = ?1", &[Value::text(uid)])?;
    for p in &resolved {
        db.execute(
            "INSERT OR IGNORE INTO music_folders (user_id, path) VALUES (?1, ?2)",
            &[Value::text(uid), Value::text(p.to_string_lossy())],
        )?;
    }
    set_setting(db, uid, "folders_custom", "1")?;
    // Tracks outside every remaining folder leave the library now.
    let rows = db.query(
        "SELECT id, path FROM music_tracks WHERE user_id = ?1 AND external = 0",
        &[Value::text(uid)],
    )?;
    let gone: Vec<String> = rows
        .iter()
        .filter(|r| !resolved.iter().any(|f| Path::new(&as_text(&r[1])).starts_with(f)))
        .map(|r| as_text(&r[0]))
        .collect();
    remove_tracks(db, uid, &gone)?;
    Ok(resolved)
}

pub fn folders_json(db: &Db, uid: &str, home: &Path) -> Json {
    let list: Vec<Json> = folders(db, uid, home)
        .iter()
        .map(|p| {
            json!({
                "path": p.to_string_lossy(),
                "display": paths::display_folder(home, p),
                "exists": p.is_dir(),
            })
        })
        .collect();
    json!({
        "folders": list,
        "custom": setting(db, uid, "folders_custom").as_deref() == Some("1"),
        "online_lookup": online_lookup(db, uid),
    })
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
    pub failed: usize,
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

/// One audio file found on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct FileInfo {
    pub path: PathBuf,
    pub size: i64,
    pub mtime: i64,
}

const MAX_FILES: usize = 200_000;
const MAX_DEPTH: usize = 32;

/// Every audio file under `roots` (hidden folders skipped, symlinked folders
/// not followed so a loop cannot trap the walk).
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
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() {
                stack.push((path, depth + 1));
            } else if (ft.is_file() || ft.is_symlink()) && tags::is_audio_path(&path) {
                let Ok(meta) = std::fs::metadata(&path) else { continue };
                if !meta.is_file() {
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

/// What a scan has to do, given the rows already indexed
/// (`path -> (id, size, mtime)`) and the files on disk.
#[derive(Debug, Default)]
pub struct ScanPlan {
    /// New or changed files: (existing id if any, file).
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

pub fn remove_tracks(db: &Db, uid: &str, ids: &[String]) -> Result<(), AppError> {
    for id in ids {
        let args = [Value::text(uid), Value::text(id)];
        db.execute("DELETE FROM music_tracks WHERE user_id = ?1 AND id = ?2", &args)?;
        db.execute("DELETE FROM music_favorites WHERE user_id = ?1 AND track_id = ?2", &args)?;
        db.execute("DELETE FROM music_plays WHERE user_id = ?1 AND track_id = ?2", &args)?;
        db.execute(
            "DELETE FROM music_playlist_items WHERE track_id = ?2 AND playlist_id IN \
             (SELECT id FROM music_playlists WHERE user_id = ?1)",
            &args,
        )?;
    }
    if !ids.is_empty() {
        crate::store::compact_all_playlists(db, uid)?;
    }
    Ok(())
}

/// Tags read off the plugin thread, ready to be written.
pub struct ReadResult {
    pub id: Option<String>,
    pub file: FileInfo,
    pub tags: Result<tags::TrackTags, String>,
}

fn read_batch(batch: Vec<(Option<String>, FileInfo)>) -> Vec<ReadResult> {
    batch
        .into_iter()
        .map(|(id, file)| {
            let tags = tags::read_tags(&file.path);
            ReadResult { id, file, tags }
        })
        .collect()
}

/// Store one file's tags (and its cover) as a track row.
pub fn upsert(
    db: &Db,
    uid: &str,
    covers_dir: &Path,
    folder_art: &mut HashMap<PathBuf, Option<String>>,
    r: &ReadResult,
) -> Result<String, AppError> {
    let t = match &r.tags {
        Ok(t) => t.clone(),
        // An unreadable file is still a file: index it by name, no tags.
        Err(_) => tags::TrackTags::default(),
    };
    let folder = r.file.path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut cover = String::new();
    if let Some(c) = &t.cover {
        cover = covers::store(covers_dir, &c.data, c.ext).unwrap_or_default();
    }
    if cover.is_empty() {
        cover = folder_art
            .entry(folder.clone())
            .or_insert_with(|| {
                let img = covers::folder_image(&folder)?;
                let data = std::fs::read(&img).ok().filter(|d| d.len() <= 16 * 1024 * 1024)?;
                let ext = tags::sniff_image(&data)?;
                covers::store(covers_dir, &data, ext).ok()
            })
            .clone()
            .unwrap_or_default();
    }
    let ext = r
        .file
        .path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let id = r.id.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    db.execute(
        "INSERT INTO music_tracks (id, user_id, path, folder, file_size, file_mtime, ext, title, artist, \
           album, album_artist, genre, year, track_no, disc_no, duration_ms, bitrate, cover) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18) \
         ON CONFLICT(user_id, path) DO UPDATE SET folder = excluded.folder, file_size = excluded.file_size, \
           file_mtime = excluded.file_mtime, ext = excluded.ext, title = excluded.title, \
           artist = excluded.artist, album = excluded.album, album_artist = excluded.album_artist, \
           genre = excluded.genre, year = excluded.year, track_no = excluded.track_no, \
           disc_no = excluded.disc_no, duration_ms = excluded.duration_ms, bitrate = excluded.bitrate, \
           cover = excluded.cover, looked_up = 0",
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(r.file.path.to_string_lossy()),
            Value::text(folder.to_string_lossy()),
            Value::Int(r.file.size),
            Value::Int(r.file.mtime),
            Value::text(ext),
            Value::text(&t.title),
            Value::text(&t.artist),
            Value::text(&t.album),
            Value::text(&t.album_artist),
            Value::text(&t.genre),
            Value::Int(t.year),
            Value::Int(t.track_no),
            Value::Int(t.disc_no),
            Value::Int(t.duration_ms),
            Value::Int(t.bitrate),
            Value::text(cover),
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
    pub failed: usize,
}

/// Bring the index in step with the folders. Incremental: only new files and
/// files whose size or modification time changed are read again (`full`
/// re-reads everything). The caller claims the slot with [`begin_scan`] first.
pub async fn scan(db: &Db, uid: &str, home: &Path, full: bool) -> Result<ScanReport, AppError> {
    scan_paced(db, uid, home, full, &mut |_| {})
}

/// [`scan`] without a runtime, calling `pace` after every batch of 48 files
/// read (Lite's indexer sleeps there, so a first scan leaves the CPU to the
/// user).
pub fn scan_paced(db: &Db, uid: &str, home: &Path, full: bool, pace: &mut dyn FnMut(&ScanStatus)) -> Result<ScanReport, AppError> {
    let result = scan_inner(db, uid, home, full, pace);
    let now = chrono_now();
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

fn chrono_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    secs.to_string()
}

fn scan_inner(db: &Db, uid: &str, home: &Path, full: bool, pace: &mut dyn FnMut(&ScanStatus)) -> Result<ScanReport, AppError> {
    let roots = folders(db, uid, home);
    let files = walk(&roots);
    let rows = db.query(
        // Streamed Discover rows are not files: the scan leaves them alone.
        "SELECT path, id, file_size, file_mtime, external FROM music_tracks WHERE user_id = ?1 AND source = ''",
        &[Value::text(uid)],
    )?;
    let existing: HashMap<String, (String, i64, i64)> = rows
        .iter()
        .map(|r| (as_text(&r[0]), (as_text(&r[1]), as_int(&r[2]), as_int(&r[3]))))
        .collect();
    // Opened files outside the folders: not part of the walk, so not
    // "removed" unless the file itself is gone.
    let external: HashMap<String, String> = rows
        .iter()
        .filter(|r| as_int(&r[4]) != 0)
        .map(|r| (as_text(&r[1]), as_text(&r[0])))
        .collect();
    let mut plan = plan(&existing, &files, full);
    plan.removed.retain(|id| external.get(id).is_none_or(|path| !Path::new(path).is_file()));
    // An opened file that now lies inside a library folder joins the library.
    let on_disk: HashSet<String> = files.iter().map(|f| f.path.to_string_lossy().into_owned()).collect();
    for (id, path) in &external {
        if on_disk.contains(path) {
            db.execute(
                "UPDATE music_tracks SET external = 0 WHERE user_id = ?1 AND id = ?2",
                &[Value::text(uid), Value::text(id)],
            )?;
        }
    }
    let mut rep = ScanReport { total: files.len(), unchanged: plan.unchanged, ..Default::default() };
    update_status(uid, |s| {
        s.phase = "reading".into();
        s.total = plan.to_read.len();
    });
    let covers_dir = paths::covers_dir(home);
    let mut folder_art: HashMap<PathBuf, Option<String>> = HashMap::new();
    let mut done = 0usize;
    for chunk in plan.to_read.chunks(48) {
        let results = read_batch(chunk.to_vec());
        let dir = covers_dir.clone();
        db.execute("BEGIN", &[])?;
        for r in &results {
            let is_new = r.id.is_none();
            match upsert(db, uid, &dir, &mut folder_art, r) {
                Ok(_) => {
                    if r.tags.is_err() {
                        rep.failed += 1;
                    }
                    if is_new {
                        rep.added += 1;
                    } else {
                        rep.updated += 1;
                    }
                }
                Err(_) => rep.failed += 1,
            }
        }
        db.execute("COMMIT", &[])?;
        done += results.len();
        let (a, u, f) = (rep.added, rep.updated, rep.failed);
        update_status(uid, |s| {
            s.done = done;
            s.added = a;
            s.updated = u;
            s.failed = f;
        });
        pace(&scan_status(uid));
    }
    remove_tracks(db, uid, &plan.removed)?;
    rep.removed = plan.removed.len();
    let removed = rep.removed;
    update_status(uid, |s| s.removed = removed);
    set_setting(db, uid, "last_scan", &chrono_now())?;
    Ok(rep)
}

/// Re-read one file after its tags were written.
pub async fn reread(db: &Db, uid: &str, home: &Path, id: &str) -> Result<(), AppError> {
    reread_blocking(db, uid, home, id)
}

/// [`reread`] without a runtime.
pub fn reread_blocking(db: &Db, uid: &str, home: &Path, id: &str) -> Result<(), AppError> {
    let rows = db.query(
        "SELECT path FROM music_tracks WHERE user_id = ?1 AND id = ?2",
        &[Value::text(uid), Value::text(id)],
    )?;
    let path = PathBuf::from(as_text(&rows.first().ok_or_else(|| AppError::NotFound("track not found".into()))?[0]));
    let meta = std::fs::metadata(&path).map_err(|_| AppError::NotFound("file not found".into()))?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let file = FileInfo { path, size: meta.len() as i64, mtime };
    let results = read_batch(vec![(None, file)]);
    let mut art = HashMap::new();
    let mut r = results.into_iter().next().ok_or_else(|| AppError::Internal("read failed".into()))?;
    r.id = Some(id.to_string());
    upsert(db, uid, &paths::covers_dir(home), &mut art, &r)?;
    // The file now says what was found: no need to look it up again.
    db.execute(
        "UPDATE music_tracks SET looked_up = 1 WHERE user_id = ?1 AND id = ?2",
        &[Value::text(uid), Value::text(id)],
    )?;
    Ok(())
}

/* ── Opening files from elsewhere ────────────────────────────── */

/// The most files one open request indexes (a folder or a multi-select).
pub const MAX_OPEN: usize = 500;

/// What [`open_paths`] found: the tracks in the order asked for, and how
/// many entries were skipped (missing, not audio).
#[derive(Debug, Default)]
pub struct Opened {
    pub tracks: Vec<Track>,
    pub skipped: usize,
}

/// Whether the caller may open `path` (already lexically normalised): it
/// must lie in the home, on removable media or in a library folder, and so
/// must the file it really is once symlinks are followed.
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
        // Missing: the caller answers "not found".
        Err(_) => true,
    }
}

/// Whether the scan would index `path` itself: inside a library folder and
/// not under a hidden directory (the walk skips those).
fn scanned_by_library(roots: &[PathBuf], path: &Path) -> bool {
    roots.iter().any(|r| {
        path.strip_prefix(r).is_ok_and(|rest| {
            !rest.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
        })
    })
}

fn file_info(path: &Path) -> Option<FileInfo> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Some(FileInfo { path: path.to_path_buf(), size: meta.len() as i64, mtime })
}

/// Resolve files handed over from the Files app (home-relative, `~/...` or
/// absolute paths; a folder stands for the audio files under it) to tracks.
/// A file already in the index is returned as it is (re-read when it changed
/// on disk); a new one is indexed on its own, with its tags, duration and
/// cover but no online lookup. A file outside the library folders is flagged
/// `external`: playable by id, absent from the library views.
///
/// A path outside the home, removable media and the library folders refuses
/// the whole request. A single missing file is "not found", a single
/// non-audio file a bad request; in a longer list both are skipped.
pub async fn open_paths(db: &Db, uid: &str, home: &Path, raw: &[String]) -> Result<Opened, AppError> {
    open_paths_blocking(db, uid, home, raw)
}

/// [`open_paths`] without a runtime.
pub fn open_paths_blocking(db: &Db, uid: &str, home: &Path, raw: &[String]) -> Result<Opened, AppError> {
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
            let found = walk(std::slice::from_ref(&path));
            if found.is_empty() && single {
                return Err(AppError::NotFound("no music in this folder".into()));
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
        if !tags::is_audio_path(&path) {
            if single {
                return Err(AppError::BadRequest("not an audio file".into()));
            }
            skipped += 1;
            continue;
        }
        if seen.insert(path) {
            files.push(info);
        }
    }
    files.truncate(MAX_OPEN);

    // What is indexed already, and whether it changed since.
    let mut ids: Vec<Option<String>> = Vec::with_capacity(files.len());
    let mut to_read: Vec<(Option<String>, FileInfo)> = Vec::new();
    for f in &files {
        let rows = db.query(
            "SELECT id, file_size, file_mtime FROM music_tracks WHERE user_id = ?1 AND path = ?2",
            &[Value::text(uid), Value::text(f.path.to_string_lossy())],
        )?;
        match rows.first() {
            Some(r) if as_int(&r[1]) == f.size && as_int(&r[2]) == f.mtime => ids.push(Some(as_text(&r[0]))),
            Some(r) => {
                let id = as_text(&r[0]);
                to_read.push((Some(id.clone()), f.clone()));
                ids.push(Some(id));
            }
            None => {
                to_read.push((None, f.clone()));
                ids.push(None);
            }
        }
    }
    let mut new_ids: HashMap<PathBuf, String> = HashMap::new();
    let covers_dir = paths::covers_dir(home);
    let mut folder_art: HashMap<PathBuf, Option<String>> = HashMap::new();
    for chunk in to_read.chunks(48) {
        let results = read_batch(chunk.to_vec());
        for r in &results {
            let is_new = r.id.is_none();
            let id = upsert(db, uid, &covers_dir, &mut folder_art, r)?;
            let args = [Value::text(uid), Value::text(&id)];
            if is_new && !scanned_by_library(&roots, &r.file.path) {
                db.execute("UPDATE music_tracks SET external = 1 WHERE user_id = ?1 AND id = ?2", &args)?;
            }
            // A library file waits for the library's own lookup pass; an
            // opened file is never looked up on its own.
            db.execute(
                "UPDATE music_tracks SET looked_up = 1 WHERE user_id = ?1 AND id = ?2 AND external = 1",
                &args,
            )?;
            new_ids.insert(r.file.path.clone(), id);
        }
    }
    let ordered: Vec<String> = files
        .iter()
        .zip(ids)
        .filter_map(|(f, id)| id.or_else(|| new_ids.get(&f.path).cloned()))
        .collect();
    let tracks = tracks(db, uid, &TrackFilter { ids: Some(ordered.join(",")), limit: Some(5000), ..Default::default() })?;
    if tracks.is_empty() {
        return Err(AppError::NotFound("no music found".into()));
    }
    Ok(Opened { tracks, skipped })
}

/* ── Queries ─────────────────────────────────────────────────── */

/// Filters for a track listing. Empty fields do not filter.
#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(default)]
pub struct TrackFilter {
    pub q: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub folder: Option<String>,
    pub favorites: Option<bool>,
    /// Comma-separated ids (kept in the given order).
    pub ids: Option<String>,
    /// `album` (default), `title`, `artist`, `added`, `plays`, `recent`.
    pub sort: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

fn like(s: &str) -> String {
    let escaped = s.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{escaped}%")
}

pub fn tracks(db: &Db, uid: &str, f: &TrackFilter) -> Result<Vec<Track>, AppError> {
    let mut sql = format!("SELECT {} {TRACK_FROM} WHERE t.user_id = ?1", track_cols());
    // Opened files show up when asked for by id (the queue, recently played,
    // playlists) or as favourites, never in the browsing views.
    if f.ids.is_none() && f.favorites != Some(true) {
        sql += &format!(" AND {IN_LIBRARY}");
    }
    let mut args = vec![Value::text(uid)];
    let mut bind = |sql: &mut String, clause: &str, v: Value| {
        args.push(v);
        *sql += &clause.replace("?N", &format!("?{}", args.len()));
    };
    if let Some(q) = f.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        bind(
            &mut sql,
            &format!(
                " AND ({D_TITLE} LIKE ?N ESCAPE '\\' OR {D_ARTIST} LIKE ?N ESCAPE '\\' \
                 OR {D_ALBUM} LIKE ?N ESCAPE '\\' OR {D_ALBUM_ARTIST} LIKE ?N ESCAPE '\\' \
                 OR t.genre LIKE ?N ESCAPE '\\' OR t.path LIKE ?N ESCAPE '\\')"
            ),
            Value::text(like(q)),
        );
    }
    if let Some(a) = f.artist.as_deref() {
        bind(&mut sql, &format!(" AND ({D_ALBUM_ARTIST} = ?N OR {D_ARTIST} = ?N)"), Value::text(a.trim()));
    }
    if let Some(a) = f.album.as_deref() {
        bind(&mut sql, &format!(" AND {D_ALBUM} = ?N"), Value::text(a.trim()));
    }
    if let Some(a) = f.album_artist.as_deref() {
        bind(&mut sql, &format!(" AND {D_ALBUM_ARTIST} = ?N"), Value::text(a.trim()));
    }
    if let Some(g) = f.genre.as_deref() {
        bind(&mut sql, " AND t.genre = ?N", Value::text(g.trim()));
    }
    if let Some(dir) = f.folder.as_deref() {
        bind(&mut sql, " AND t.folder = ?N", Value::text(dir));
    }
    if f.favorites == Some(true) {
        sql += " AND f.track_id IS NOT NULL";
    }
    let ids: Vec<String> = f
        .ids
        .as_deref()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(2000)
        .map(str::to_string)
        .collect();
    if f.ids.is_some() {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let first = args.len() + 1;
        let marks: Vec<String> = (0..ids.len()).map(|i| format!("?{}", first + i)).collect();
        sql += &format!(" AND t.id IN ({})", marks.join(","));
        args.extend(ids.iter().map(Value::text));
    }
    sql += match f.sort.as_deref().unwrap_or("album") {
        "title" => " ORDER BY 5 COLLATE NOCASE, t.path",
        "artist" => " ORDER BY 6 COLLATE NOCASE, 7 COLLATE NOCASE, t.disc_no, t.track_no",
        "added" => " ORDER BY t.added_at DESC, t.path",
        "plays" => " ORDER BY t.play_count DESC, t.last_played DESC",
        "recent" => " ORDER BY t.last_played DESC",
        _ => " ORDER BY 8 COLLATE NOCASE, 7 COLLATE NOCASE, t.disc_no, t.track_no, 5 COLLATE NOCASE, t.path",
    };
    let limit = f.limit.unwrap_or(500).clamp(1, 5000);
    let offset = f.offset.unwrap_or(0).max(0);
    sql += &format!(" LIMIT {limit} OFFSET {offset}");
    let mut out: Vec<Track> = db.query(&sql, &args)?.iter().map(|r| Track::from_row(r)).collect();
    if !ids.is_empty() {
        let order: HashMap<&str, usize> = ids.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
        out.sort_by_key(|t| order.get(t.id.as_str()).copied().unwrap_or(usize::MAX));
    }
    Ok(out)
}

pub fn track(db: &Db, uid: &str, id: &str) -> Result<Option<Track>, AppError> {
    Ok(tracks(db, uid, &TrackFilter { ids: Some(id.to_string()), ..Default::default() })?.into_iter().next())
}

/// An album's tracks in album order.
pub fn album_tracks(db: &Db, uid: &str, album: &str, album_artist: Option<&str>) -> Result<Vec<Track>, AppError> {
    let mut sql = format!(
        "SELECT {} {TRACK_FROM} WHERE t.user_id = ?1 AND {IN_LIBRARY} AND {D_ALBUM} = ?2",
        track_cols()
    );
    let mut args = vec![Value::text(uid), Value::text(album)];
    if let Some(a) = album_artist.filter(|a| !a.is_empty()) {
        sql += &format!(" AND {D_ALBUM_ARTIST} = ?3");
        args.push(Value::text(a));
    }
    sql += &format!(" ORDER BY {ALBUM_ORDER}");
    Ok(db.query(&sql, &args)?.iter().map(|r| Track::from_row(r)).collect())
}

pub fn artists(db: &Db, uid: &str, q: Option<&str>) -> Result<Json, AppError> {
    let mut sql = format!(
        "SELECT {D_ALBUM_ARTIST} AS name, COUNT(DISTINCT {D_ALBUM}), COUNT(*), MAX({D_COVER}) \
         FROM music_tracks t WHERE t.user_id = ?1 AND {IN_LIBRARY}"
    );
    let mut args = vec![Value::text(uid)];
    if let Some(q) = q.map(str::trim).filter(|s| !s.is_empty()) {
        sql += &format!(" AND {D_ALBUM_ARTIST} LIKE ?2 ESCAPE '\\'");
        args.push(Value::text(like(q)));
    }
    sql += " GROUP BY name ORDER BY name = '', name COLLATE NOCASE LIMIT 5000";
    let rows = db.query(&sql, &args)?;
    Ok(Json::Array(
        rows.iter()
            .map(|r| {
                json!({
                    "name": as_text(&r[0]),
                    "albums": as_int(&r[1]),
                    "tracks": as_int(&r[2]),
                    "cover_url": cover_url(&as_text(&r[3])),
                })
            })
            .collect(),
    ))
}

#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(default)]
pub struct AlbumFilter {
    pub q: Option<String>,
    pub artist: Option<String>,
    pub genre: Option<String>,
    /// `name` (default), `artist`, `year`, `added`.
    pub sort: Option<String>,
    pub limit: Option<i64>,
}

pub fn albums(db: &Db, uid: &str, f: &AlbumFilter) -> Result<Json, AppError> {
    let mut sql = format!(
        "SELECT {D_ALBUM} AS name, {D_ALBUM_ARTIST} AS artist, MAX({D_YEAR}), COUNT(*), MAX({D_COVER}), \
         SUM(t.duration_ms), MAX(t.added_at), MIN(t.genre) \
         FROM music_tracks t WHERE t.user_id = ?1 AND {IN_LIBRARY} AND {D_ALBUM} <> ''"
    );
    let mut args = vec![Value::text(uid)];
    if let Some(q) = f.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        args.push(Value::text(like(q)));
        let n = args.len();
        sql += &format!(" AND ({D_ALBUM} LIKE ?{n} ESCAPE '\\' OR {D_ALBUM_ARTIST} LIKE ?{n} ESCAPE '\\')");
    }
    if let Some(a) = f.artist.as_deref() {
        args.push(Value::text(a.trim()));
        let n = args.len();
        sql += &format!(" AND ({D_ALBUM_ARTIST} = ?{n} OR {D_ARTIST} = ?{n})");
    }
    if let Some(g) = f.genre.as_deref() {
        args.push(Value::text(g.trim()));
        sql += &format!(" AND t.genre = ?{}", args.len());
    }
    sql += " GROUP BY name, artist";
    sql += match f.sort.as_deref().unwrap_or("name") {
        "artist" => " ORDER BY artist COLLATE NOCASE, 3, name COLLATE NOCASE",
        "year" => " ORDER BY 3 DESC, name COLLATE NOCASE",
        "added" => " ORDER BY 7 DESC",
        _ => " ORDER BY name COLLATE NOCASE, artist COLLATE NOCASE",
    };
    sql += &format!(" LIMIT {}", f.limit.unwrap_or(2000).clamp(1, 5000));
    let rows = db.query(&sql, &args)?;
    Ok(Json::Array(
        rows.iter()
            .map(|r| {
                json!({
                    "name": as_text(&r[0]),
                    "artist": as_text(&r[1]),
                    "year": as_int(&r[2]),
                    "tracks": as_int(&r[3]),
                    "cover_url": cover_url(&as_text(&r[4])),
                    "duration_ms": as_int(&r[5]),
                    "genre": as_text(&r[7]),
                })
            })
            .collect(),
    ))
}

pub fn genres(db: &Db, uid: &str) -> Result<Json, AppError> {
    let rows = db.query(
        &format!(
            "SELECT t.genre, COUNT(*), COUNT(DISTINCT {D_ALBUM}), MAX({D_COVER}) FROM music_tracks t \
             WHERE t.user_id = ?1 AND {IN_LIBRARY} AND t.genre <> '' GROUP BY t.genre ORDER BY t.genre COLLATE NOCASE"
        ),
        &[Value::text(uid)],
    )?;
    Ok(Json::Array(
        rows.iter()
            .map(|r| {
                json!({
                    "name": as_text(&r[0]),
                    "tracks": as_int(&r[1]),
                    "albums": as_int(&r[2]),
                    "cover_url": cover_url(&as_text(&r[3])),
                })
            })
            .collect(),
    ))
}

/// The folder browser: with no `path`, the library roots; with one, its
/// sub-folders that hold music and the tracks directly inside it.
pub fn folder_view(db: &Db, uid: &str, home: &Path, path: Option<&str>) -> Result<Json, AppError> {
    let roots = folders(db, uid, home);
    let root_json = |p: &Path| json!({ "path": p.to_string_lossy(), "name": paths::display_folder(home, p) });
    let Some(path) = path.map(str::trim).filter(|p| !p.is_empty()) else {
        return Ok(json!({
            "path": null,
            "parent": null,
            "folders": roots.iter().map(|p| root_json(p)).collect::<Vec<_>>(),
            "tracks": [],
        }));
    };
    let dir = PathBuf::from(path);
    if !roots.iter().any(|r| dir.starts_with(r)) {
        return Err(AppError::BadRequest("not a library folder".into()));
    }
    let prefix = format!("{}/", dir.to_string_lossy().trim_end_matches('/'));
    let rows = db.query(
        "SELECT folder, COUNT(*) FROM music_tracks WHERE user_id = ?1 AND external = 0 AND substr(folder, 1, length(?2)) = ?2 \
         GROUP BY folder",
        &[Value::text(uid), Value::text(&prefix)],
    )?;
    let mut subs: HashMap<String, i64> = HashMap::new();
    for r in &rows {
        let folder = as_text(&r[0]);
        let rest = &folder[prefix.len()..];
        let first = rest.split('/').next().unwrap_or("");
        if !first.is_empty() {
            *subs.entry(first.to_string()).or_default() += as_int(&r[1]);
        }
    }
    let mut subs: Vec<(String, i64)> = subs.into_iter().collect();
    subs.sort_by_key(|(n, _)| n.to_lowercase());
    let tracks = tracks(
        db,
        uid,
        &TrackFilter { folder: Some(dir.to_string_lossy().into_owned()), limit: Some(5000), ..Default::default() },
    )?;
    let parent = if roots.contains(&dir) {
        None
    } else {
        dir.parent().map(|p| p.to_string_lossy().into_owned())
    };
    Ok(json!({
        "path": dir.to_string_lossy(),
        "name": dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        "display": paths::display_folder(home, &dir),
        "parent": parent,
        "folders": subs.iter().map(|(n, c)| json!({
            "path": format!("{prefix}{n}"),
            "name": n,
            "tracks": c,
        })).collect::<Vec<_>>(),
        "tracks": tracks.iter().map(|t| t.json(home)).collect::<Vec<_>>(),
    }))
}

/// Every track in `dir` and below it, in folder then album order.
pub fn tracks_under(db: &Db, uid: &str, dir: &Path) -> Result<Vec<Track>, AppError> {
    let base = dir.to_string_lossy().trim_end_matches('/').to_string();
    let prefix = format!("{base}/");
    let rows = db.query(
        &format!(
            "SELECT {} {TRACK_FROM} WHERE t.user_id = ?1 AND {IN_LIBRARY} AND (t.folder = ?2 OR substr(t.folder, 1, length(?3)) = ?3) \
             ORDER BY t.folder, {ALBUM_ORDER} LIMIT 5000",
            track_cols()
        ),
        &[Value::text(uid), Value::text(&base), Value::text(&prefix)],
    )?;
    Ok(rows.iter().map(|r| Track::from_row(r)).collect())
}

/// Recently played tracks, newest first, each once.
pub fn recent(db: &Db, uid: &str, limit: i64) -> Result<Vec<Track>, AppError> {
    let rows = db.query(
        "SELECT track_id, MAX(id) AS last FROM music_plays WHERE user_id = ?1 GROUP BY track_id \
         ORDER BY last DESC LIMIT ?2",
        &[Value::text(uid), Value::Int(limit.clamp(1, 500))],
    )?;
    let ids: Vec<String> = rows.iter().map(|r| as_text(&r[0])).collect();
    tracks(db, uid, &TrackFilter { ids: Some(ids.join(",")), ..Default::default() })
}

/// Counts for the window's header and the assistant's overview.
pub fn summary(db: &Db, uid: &str) -> Result<Json, AppError> {
    let rows = db.query(
        &format!(
            "SELECT COUNT(*), COUNT(DISTINCT {D_ALBUM}), COUNT(DISTINCT {D_ALBUM_ARTIST}), \
             COALESCE(SUM(t.duration_ms), 0) FROM music_tracks t WHERE t.user_id = ?1 AND {IN_LIBRARY}"
        ),
        &[Value::text(uid)],
    )?;
    let r = rows.first().cloned().unwrap_or_default();
    let get = |i: usize| r.get(i).map(as_int).unwrap_or(0);
    Ok(json!({ "tracks": get(0), "albums": get(1), "artists": get(2), "duration_ms": get(3) }))
}

pub fn search(db: &Db, uid: &str, home: &Path, q: &str, limit: i64) -> Result<Json, AppError> {
    let songs = tracks(db, uid, &TrackFilter { q: Some(q.into()), limit: Some(limit), sort: Some("title".into()), ..Default::default() })?;
    let albums = albums(db, uid, &AlbumFilter { q: Some(q.into()), limit: Some(limit.min(24)), ..Default::default() })?;
    let artists = artists(db, uid, Some(q))?;
    let artists = Json::Array(artists.as_array().map(|a| a.iter().take(limit.min(24) as usize).cloned().collect()).unwrap_or_default());
    Ok(json!({
        "tracks": songs.iter().map(|t| t.json(home)).collect::<Vec<_>>(),
        "albums": albums,
        "artists": artists,
    }))
}

#[cfg(test)]
pub mod test_db {
    //! A throwaway database with the plugin's migrations applied.
    use super::*;

    pub fn open(dir: &Path) -> Db {
        let path = dir.join("music-test.db");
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
mod tests {
    use super::*;
    use crate::tags::fixtures;
    use lofty::config::WriteOptions;
    use lofty::prelude::*;
    use lofty::tag::{Tag, TagType};

    fn tagged_mp3(path: &Path, title: &str, artist: &str, album: &str, track: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, fixtures::mp3(20)).unwrap();
        let mut tag = Tag::new(TagType::Id3v2);
        tag.set_title(title.into());
        tag.set_artist(artist.into());
        tag.set_album(album.into());
        tag.set_genre("Jazz".into());
        tag.set_track(track);
        tag.save_to_path(path, WriteOptions::default()).unwrap();
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    #[test]
    fn plan_reads_only_new_and_changed_files() {
        let f = |p: &str, size, mtime| FileInfo { path: PathBuf::from(p), size, mtime };
        let mut existing = HashMap::new();
        existing.insert("/m/a.mp3".to_string(), ("A".to_string(), 10, 100));
        existing.insert("/m/b.mp3".to_string(), ("B".to_string(), 10, 100));
        existing.insert("/m/gone.mp3".to_string(), ("G".to_string(), 10, 100));
        let files = vec![f("/m/a.mp3", 10, 100), f("/m/b.mp3", 11, 100), f("/m/new.mp3", 5, 5)];
        let p = plan(&existing, &files, false);
        assert_eq!(p.unchanged, 1);
        assert_eq!(p.removed, vec!["G".to_string()]);
        let read: Vec<_> = p.to_read.iter().map(|(id, f)| (id.clone(), f.path.clone())).collect();
        assert_eq!(read, vec![(Some("B".into()), PathBuf::from("/m/b.mp3")), (None, PathBuf::from("/m/new.mp3"))]);
        assert_eq!(plan(&existing, &files, true).to_read.len(), 3);
    }

    #[test]
    fn a_scan_indexes_tags_covers_and_follows_changes() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let music = home.join("Music");
        tagged_mp3(&music.join("Kind of Blue/01.mp3"), "So What", "Miles Davis", "Kind of Blue", 1);
        tagged_mp3(&music.join("Kind of Blue/02.mp3"), "Freddie Freeloader", "Miles Davis", "Kind of Blue", 2);
        std::fs::write(music.join("Kind of Blue/cover.jpg"), b"\xFF\xD8\xFFfolder-art").unwrap();
        std::fs::create_dir_all(music.join("Loose")).unwrap();
        std::fs::write(music.join("Loose/Nina Simone - Sinnerman.wav"), fixtures::wav(500)).unwrap();
        std::fs::write(music.join("Loose/notes.txt"), b"not audio").unwrap();
        std::fs::create_dir_all(music.join(".hidden")).unwrap();
        std::fs::write(music.join(".hidden/x.mp3"), fixtures::mp3(2)).unwrap();

        let db = test_db::open(dir.path());
        let uid = "u1";
        assert!(begin_scan(uid));
        assert!(!begin_scan(uid), "one scan at a time");
        let rep = rt().block_on(scan(&db, uid, &home, false)).unwrap();
        assert_eq!((rep.total, rep.added, rep.removed), (3, 3, 0));
        assert!(!scan_status(uid).running);

        let all = tracks(&db, uid, &TrackFilter::default()).unwrap();
        assert_eq!(all.len(), 3);
        let so_what = all.iter().find(|t| t.title == "So What").unwrap();
        assert_eq!(so_what.album, "Kind of Blue");
        assert!(covers::valid_key(&so_what.cover), "folder art is the album cover");
        let sinnerman = all.iter().find(|t| t.title == "Sinnerman").unwrap();
        assert_eq!(sinnerman.artist, "Nina Simone", "artist guessed from the file name");
        assert_eq!(sinnerman.duration_ms, 500);

        let albums = albums(&db, uid, &AlbumFilter::default()).unwrap();
        assert_eq!(albums.as_array().unwrap().len(), 1);
        assert_eq!(albums[0]["tracks"], 2);
        let order: Vec<String> = album_tracks(&db, uid, "Kind of Blue", Some("Miles Davis"))
            .unwrap()
            .into_iter()
            .map(|t| t.title)
            .collect();
        assert_eq!(order, vec!["So What", "Freddie Freeloader"]);
        assert_eq!(genres(&db, uid).unwrap()[0]["name"], "Jazz");
        assert_eq!(artists(&db, uid, Some("miles")).unwrap().as_array().unwrap().len(), 1);
        let found = tracks(&db, uid, &TrackFilter { q: Some("freddie".into()), ..Default::default() }).unwrap();
        assert_eq!(found.len(), 1);
        let view = folder_view(&db, uid, &home, Some(&music.to_string_lossy())).unwrap();
        let subs: Vec<&str> = view["folders"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
        assert_eq!(subs, vec!["Kind of Blue", "Loose"]);
        assert!(folder_view(&db, uid, &home, Some("/etc")).is_err());

        // Unchanged files are not read again; a removed file leaves.
        std::fs::remove_file(music.join("Loose/Nina Simone - Sinnerman.wav")).unwrap();
        assert!(begin_scan(uid));
        let rep = rt().block_on(scan(&db, uid, &home, false)).unwrap();
        assert_eq!((rep.unchanged, rep.added, rep.updated, rep.removed), (2, 0, 0, 1));
        // Another user's library is separate.
        assert!(tracks(&db, "u2", &TrackFilter::default()).unwrap().is_empty());
    }

    #[test]
    fn custom_folders_must_stay_home_and_prune_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        tagged_mp3(&home.join("Music/a.mp3"), "A", "X", "Y", 1);
        tagged_mp3(&home.join("Other/b.mp3"), "B", "X", "Y", 2);
        let db = test_db::open(dir.path());
        assert_eq!(folders(&db, "u", &home), vec![home.join("Music")]);
        set_folders(&db, "u", &home, &["~/Music".into(), "Other".into()]).unwrap();
        assert!(begin_scan("u"));
        rt().block_on(scan(&db, "u", &home, false)).unwrap();
        assert_eq!(tracks(&db, "u", &TrackFilter::default()).unwrap().len(), 2);
        assert!(set_folders(&db, "u", &home, &["/etc".into()]).is_err());
        set_folders(&db, "u", &home, &["~/Other".into()]).unwrap();
        let left = tracks(&db, "u", &TrackFilter::default()).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].title, "B");
    }

    #[test]
    fn opening_files_indexes_them_without_polluting_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        tagged_mp3(&home.join("Music/Album/01.mp3"), "In Library", "X", "Album", 1);
        tagged_mp3(&home.join("Downloads/loose.mp3"), "Loose Song", "Y", "Single", 1);
        std::fs::write(home.join("Downloads/notes.txt"), b"not audio").unwrap();
        tagged_mp3(&dir.path().join("elsewhere/secret.mp3"), "Secret", "Z", "Other", 1);
        let db = test_db::open(dir.path());
        let uid = "opener";
        assert!(begin_scan(uid));
        rt().block_on(scan(&db, uid, &home, false)).unwrap();
        let lib_id = tracks(&db, uid, &TrackFilter::default()).unwrap()[0].id.clone();
        let open = |raw: &[&str]| {
            let raw: Vec<String> = raw.iter().map(|s| s.to_string()).collect();
            rt().block_on(open_paths(&db, uid, &home, &raw))
        };

        // Already indexed: the same track comes back, by home-relative path.
        let got = open(&["Music/Album/01.mp3"]).unwrap();
        assert_eq!(got.tracks.len(), 1);
        assert_eq!(got.tracks[0].id, lib_id);

        // Inside the home but outside the library: indexed, flagged external.
        let got = open(&["~/Downloads/loose.mp3"]).unwrap();
        let loose = got.tracks[0].clone();
        assert_eq!(loose.title, "Loose Song");
        assert!(loose.duration_ms > 0);
        let again = open(&[&home.join("Downloads/loose.mp3").to_string_lossy()]).unwrap();
        assert_eq!(again.tracks[0].id, loose.id, "opening twice keeps one row");
        let external = db
            .query("SELECT external, looked_up FROM music_tracks WHERE id = ?1", &[Value::text(&loose.id)])
            .unwrap();
        assert_eq!((as_int(&external[0][0]), as_int(&external[0][1])), (1, 1), "no online lookup for it");
        // ... and out of the library views, but playable by id.
        assert_eq!(tracks(&db, uid, &TrackFilter::default()).unwrap().len(), 1);
        assert_eq!(summary(&db, uid).unwrap()["tracks"], 1);
        assert!(albums(&db, uid, &AlbumFilter::default()).unwrap().as_array().unwrap().iter().all(|a| a["name"] != "Single"));
        assert!(track(&db, uid, &loose.id).unwrap().is_some());

        // Outside the home: refused. Missing: not found. Not audio: bad request.
        let outside = dir.path().join("elsewhere/secret.mp3");
        assert!(matches!(open(&[&outside.to_string_lossy()]), Err(AppError::BadRequest(_))));
        assert!(matches!(open(&["~/../elsewhere/secret.mp3"]), Err(AppError::BadRequest(_))));
        assert!(matches!(open(&["/etc/passwd"]), Err(AppError::BadRequest(_))));
        assert!(matches!(open(&["Downloads/nope.mp3"]), Err(AppError::NotFound(_))));
        assert!(matches!(open(&["Downloads/notes.txt"]), Err(AppError::BadRequest(_))));
        // A symlink in the home pointing outside it is refused too.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, home.join("Downloads/link.mp3")).unwrap();
            assert!(matches!(open(&["Downloads/link.mp3"]), Err(AppError::BadRequest(_))));
        }

        // A folder or several paths: the audio files, in order, the rest skipped.
        let got = open(&["Downloads"]).unwrap();
        assert_eq!(got.tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec![loose.id.as_str()]);
        let got = open(&["Downloads/loose.mp3", "Music/Album/01.mp3", "Downloads/notes.txt"]).unwrap();
        assert_eq!(got.tracks.iter().map(|t| t.id.clone()).collect::<Vec<_>>(), vec![loose.id.clone(), lib_id.clone()]);
        assert_eq!(got.skipped, 1);

        std::fs::remove_file(home.join("Downloads/link.mp3")).ok();
        // A rescan keeps the opened file; once it is gone, it leaves.
        assert!(begin_scan(uid));
        let rep = rt().block_on(scan(&db, uid, &home, false)).unwrap();
        assert_eq!(rep.removed, 0);
        assert!(track(&db, uid, &loose.id).unwrap().is_some());
        // Its folder joins the library: the file becomes a library track.
        set_folders(&db, uid, &home, &["~/Music".into(), "~/Downloads".into()]).unwrap();
        assert!(track(&db, uid, &loose.id).unwrap().is_some(), "setting folders keeps opened files");
        assert!(begin_scan(uid));
        rt().block_on(scan(&db, uid, &home, false)).unwrap();
        assert_eq!(tracks(&db, uid, &TrackFilter::default()).unwrap().len(), 2);
        set_folders(&db, uid, &home, &["~/Music".into()]).unwrap();
        let got = open(&["Downloads/loose.mp3"]).unwrap();
        let id2 = got.tracks[0].id.clone();
        std::fs::remove_file(home.join("Downloads/loose.mp3")).unwrap();
        assert!(begin_scan(uid));
        let rep = rt().block_on(scan(&db, uid, &home, false)).unwrap();
        assert_eq!(rep.removed, 1);
        assert!(track(&db, uid, &id2).unwrap().is_none());
    }
}
