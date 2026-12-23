//! Read queries and the small writes the window and the assistant make:
//! listing items for a view or a search, one item in full, places, cameras,
//! albums, favourites.
//!
//! A listing is compact (`[id, taken_ts, kind, favourite, seconds,
//! version]` per item) so the window can hold the whole timeline of a large library in
//! memory and virtualise the grid; the full record is fetched per photo.

use std::path::Path;

use serde::Deserialize;
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_opt_text, as_text};

use crate::library::now_secs;
use crate::{media, meta, paths};

/// What to list. Empty fields do not filter.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct Filter {
    /// `all` (default), `favorites`, `videos`, `photos`, `recent`, `trash`.
    pub view: Option<String>,
    pub album_id: Option<i64>,
    /// Album by name (loose match), for the assistant.
    pub album: Option<String>,
    /// Comma-separated ids.
    pub ids: Option<String>,
    pub q: Option<String>,
    /// `YYYY-MM-DD` (inclusive) or `YYYY-MM` or `YYYY`.
    pub from: Option<String>,
    pub to: Option<String>,
    /// `MM-DD`: taken on this day of any year ("this day in past years",
    /// the desktop widget). Combine with `to` to leave this year out.
    pub day: Option<String>,
    /// Place name (city, region or country), matched against the names
    /// looked up for each photo's location.
    pub place: Option<String>,
    /// Place grid cells from the Places view (`41.90,12.50`), several
    /// joined by `;`.
    pub place_key: Option<String>,
    pub camera: Option<String>,
    pub favorites: Option<bool>,
    /// `photo` or `video`.
    pub kind: Option<String>,
    pub limit: Option<i64>,
    /// Set by the caller after geocoding `place`: south, west, north, east.
    #[serde(skip)]
    pub bbox: Option<(f64, f64, f64, f64)>,
}

pub fn like(s: &str) -> String {
    let escaped = s.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{escaped}%")
}

/// The first and last wall-clock second a `from`/`to` bound covers.
pub fn date_bound(s: &str, end: bool) -> Option<i64> {
    let s = s.trim();
    let (y, m, d) = match s.len() {
        4 => (s.parse::<i32>().ok()?, if end { 12 } else { 1 }, if end { 31 } else { 1 }),
        7 => {
            let y = s[..4].parse::<i32>().ok()?;
            let m = s[5..7].parse::<u32>().ok()?;
            let d = if end {
                let next = if m == 12 { chrono::NaiveDate::from_ymd_opt(y + 1, 1, 1) } else { chrono::NaiveDate::from_ymd_opt(y, m + 1, 1) }?;
                next.pred_opt()?.format("%d").to_string().parse().ok()?
            } else {
                1
            };
            (y, m, d)
        }
        _ => {
            let date = chrono::NaiveDate::parse_from_str(&s[..s.len().min(10)], "%Y-%m-%d").ok()?;
            use chrono::Datelike;
            (date.year(), date.month(), date.day())
        }
    };
    let date = chrono::NaiveDate::from_ymd_opt(y, m, d)?;
    let t = if end { date.and_hms_opt(23, 59, 59)? } else { date.and_hms_opt(0, 0, 0)? };
    Some(t.and_utc().timestamp())
}

/// A `MM-DD` day of the year, checked (`02-29` is allowed), or None.
fn month_day(s: &str) -> Option<String> {
    let s = s.trim();
    let (m, d) = s.split_once('-')?;
    let (m, d) = (m.parse::<u32>().ok()?, d.parse::<u32>().ok()?);
    chrono::NaiveDate::from_ymd_opt(2024, m, d)?;
    Some(format!("{m:02}-{d:02}"))
}

/// Build the WHERE clause of a listing.
fn where_clause(db: &Db, uid: &str, f: &Filter, args: &mut Vec<Value>) -> Result<String, AppError> {
    let mut w = vec!["i.user_id = ?".to_string()];
    args.push(Value::text(uid));
    let view = f.view.as_deref().unwrap_or("all");
    if view == "trash" {
        w.push("i.trashed_at IS NOT NULL".into());
    } else {
        w.push("i.trashed_at IS NULL AND i.offline = 0".into());
    }
    match view {
        "favorites" => w.push("i.favorite = 1".into()),
        "videos" => w.push("i.kind = 'video'".into()),
        "photos" => w.push("i.kind = 'photo'".into()),
        _ => {}
    }
    if f.favorites == Some(true) {
        w.push("i.favorite = 1".into());
    }
    if let Some(k) = f.kind.as_deref().filter(|k| matches!(*k, "photo" | "video")) {
        w.push("i.kind = ?".into());
        args.push(Value::text(k));
    }
    let album_id = match (f.album_id, f.album.as_deref().filter(|s| !s.trim().is_empty())) {
        (Some(id), _) => Some(id),
        (None, Some(name)) => Some(
            find_album(db, uid, name)?.ok_or_else(|| AppError::NotFound(format!("No album called \"{name}\"")))?.0,
        ),
        _ => None,
    };
    if let Some(id) = album_id {
        // Not correlated with the outer row: SQLite runs it once, not per photo
        // (240 ms for an album of a 5,000-photo library on the laptop before).
        w.push("i.id IN (SELECT ai.item_id FROM photos_album_items ai JOIN photos_albums a ON a.id = ai.album_id WHERE a.id = ? AND a.user_id = ?)".into());
        args.push(Value::Int(id));
        args.push(Value::text(uid));
    }
    if let Some(ids) = f.ids.as_deref().filter(|s| !s.trim().is_empty()) {
        let list: Vec<i64> = ids.split(',').filter_map(|s| s.trim().parse().ok()).take(5000).collect();
        if list.is_empty() {
            w.push("0".into());
        } else {
            w.push(format!("i.id IN ({})", list.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")));
        }
    }
    if let Some(from) = f.from.as_deref().and_then(|s| date_bound(s, false)) {
        w.push("i.taken_ts >= ?".into());
        args.push(Value::Int(from));
    }
    if let Some(to) = f.to.as_deref().and_then(|s| date_bound(s, true)) {
        w.push("i.taken_ts <= ?".into());
        args.push(Value::Int(to));
    }
    if let Some(day) = f.day.as_deref().and_then(month_day) {
        w.push("strftime('%m-%d', i.taken_ts, 'unixepoch') = ?".into());
        args.push(Value::text(&day));
    }
    if let Some(cam) = f.camera.as_deref().filter(|s| !s.trim().is_empty()) {
        w.push("(i.make || ' ' || i.model) LIKE ? ESCAPE '\\'".into());
        args.push(Value::text(like(cam)));
    }
    if let Some(key) = f.place_key.as_deref().filter(|s| !s.is_empty()) {
        let keys: Vec<&str> = key.split(';').map(str::trim).filter(|k| !k.is_empty()).take(500).collect();
        w.push(format!("i.place_key IN ({})", vec!["?"; keys.len().max(1)].join(",")));
        if keys.is_empty() {
            args.push(Value::text(""));
        }
        for k in keys {
            args.push(Value::text(k));
        }
    }
    if let Some(place) = f.place.as_deref().filter(|s| !s.trim().is_empty()) {
        let mut alt = vec!["(p.name LIKE ? ESCAPE '\\' OR p.region LIKE ? ESCAPE '\\' OR p.country LIKE ? ESCAPE '\\')".to_string()];
        for _ in 0..3 {
            args.push(Value::text(like(place)));
        }
        if let Some((s, west, n, e)) = f.bbox {
            alt.push("(i.lat BETWEEN ? AND ? AND i.lon BETWEEN ? AND ?)".into());
            args.extend([s, n, west, e].map(|v| Value::text(format!("{v}"))));
        }
        w.push(format!("i.lat IS NOT NULL AND ({})", alt.join(" OR ")));
    }
    if let Some(q) = f.q.as_deref() {
        for token in q.split_whitespace().take(8) {
            let is_year = token.len() == 4 && token.chars().all(|c| c.is_ascii_digit());
            let is_month = token.len() == 7 && token.as_bytes()[4] == b'-';
            if is_year || is_month {
                w.push("i.taken_at LIKE ?".into());
                args.push(Value::text(format!("{token}%")));
                continue;
            }
            w.push(
                "(i.name LIKE ? ESCAPE '\\' OR i.folder LIKE ? ESCAPE '\\' OR (i.make || ' ' || i.model) LIKE ? ESCAPE '\\' \
                  OR i.lens LIKE ? ESCAPE '\\' OR p.name LIKE ? ESCAPE '\\' OR p.region LIKE ? ESCAPE '\\' \
                  OR p.country LIKE ? ESCAPE '\\' OR EXISTS (SELECT 1 FROM photos_album_items ai JOIN photos_albums a \
                  ON a.id = ai.album_id WHERE ai.item_id = i.id AND a.name LIKE ? ESCAPE '\\'))"
                    .into(),
            );
            for _ in 0..8 {
                args.push(Value::text(like(token)));
            }
        }
    }
    Ok(w.join(" AND "))
}

const FROM: &str = "FROM photos_items i LEFT JOIN photos_places p ON p.cell = i.place_key";

fn order(f: &Filter) -> &'static str {
    match f.view.as_deref() {
        Some("recent") => "i.added_at DESC, i.taken_ts DESC, i.id DESC",
        Some("trash") => "i.trashed_at DESC, i.id DESC",
        _ => "i.taken_ts DESC, i.id DESC",
    }
}

/// The compact listing: `[id, taken_ts, kind (0 photo, 1 video), favourite,
/// duration in seconds, version]`. The version (file time and rotation)
/// goes into thumbnail URLs, so an edited or rotated photo is fetched anew.
pub fn list(db: &Db, uid: &str, f: &Filter) -> Result<Vec<Json>, AppError> {
    let mut args = Vec::new();
    let w = where_clause(db, uid, f, &mut args)?;
    let mut limit = f.limit.unwrap_or(200_000).clamp(1, 200_000);
    if f.view.as_deref() == Some("recent") {
        limit = limit.min(500);
    }
    let sql = format!(
        "SELECT i.id, i.taken_ts, i.kind, i.favorite, i.duration_ms, i.file_mtime, i.rotation {FROM} WHERE {w} ORDER BY {} LIMIT {limit}",
        order(f)
    );
    let rows = db.query(&sql, &args)?;
    Ok(rows
        .iter()
        .map(|r| {
            json!([
                as_int(&r[0]),
                as_int(&r[1]),
                if as_text(&r[2]) == "video" { 1 } else { 0 },
                as_int(&r[3]),
                (as_int(&r[4]) + 500) / 1000,
                format!("{}-{}", as_int(&r[5]), as_int(&r[6])),
            ])
        })
        .collect())
}

/// One cell of the window's grid: what it paints without the full record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub id: i64,
    pub taken_ts: i64,
    pub video: bool,
    pub favorite: bool,
    /// Duration in whole seconds (videos).
    pub seconds: i64,
}

/// The listing as the window holds it (20 bytes an item, so a library of
/// tens of thousands stays small); same filters and order as [`list`].
pub fn rows(db: &Db, uid: &str, f: &Filter) -> Result<Vec<Row>, AppError> {
    let mut args = Vec::new();
    let w = where_clause(db, uid, f, &mut args)?;
    let mut limit = f.limit.unwrap_or(200_000).clamp(1, 200_000);
    if f.view.as_deref() == Some("recent") {
        limit = limit.min(500);
    }
    let sql = format!("SELECT i.id, i.taken_ts, i.kind, i.favorite, i.duration_ms {FROM} WHERE {w} ORDER BY {} LIMIT {limit}", order(f));
    Ok(db
        .query(&sql, &args)?
        .iter()
        .map(|r| Row { id: as_int(&r[0]), taken_ts: as_int(&r[1]), video: as_text(&r[2]) == "video", favorite: as_int(&r[3]) != 0, seconds: (as_int(&r[4]) + 500) / 1000 })
        .collect())
}

/// What a thumbnail is made from, for the items on screen.
pub fn sources(db: &Db, uid: &str, home: &Path, ids: &[i64]) -> Result<Vec<(i64, crate::thumbs::Source)>, AppError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let list = ids.iter().take(2000).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    let rows = db.query(
        &format!(
            "SELECT id, path, ext, kind, file_size, file_mtime, orientation, rotation, duration_ms, trashed_at, trash_path \
             FROM photos_items WHERE user_id = ?1 AND id IN ({list})"
        ),
        &[Value::text(uid)],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            let trashed = !matches!(r[9], Value::Null);
            let path = if trashed { as_opt_text(&r[10]).unwrap_or_else(|| as_text(&r[1])) } else { as_text(&r[1]) };
            let path = std::path::PathBuf::from(path);
            let kind = if as_text(&r[3]) == "video" { media::Kind::Video } else { media::Kind::Photo };
            (
                as_int(&r[0]),
                crate::thumbs::Source {
                    rel: crate::thumbs::cache_rel(home, &path),
                    path,
                    ext: as_text(&r[2]),
                    kind,
                    len: as_int(&r[4]).max(0) as u64,
                    mtime: as_int(&r[5]),
                    orientation: as_int(&r[6]).clamp(1, 8),
                    rotation: as_int(&r[7]),
                    duration_ms: as_int(&r[8]),
                },
            )
        })
        .collect())
}

/// The id of the picture at `path`, when the library has it.
pub fn id_at(db: &Db, uid: &str, path: &Path) -> Option<i64> {
    let args = [Value::text(uid), Value::text(path.to_string_lossy())];
    let rows = db.query("SELECT id FROM photos_items WHERE user_id = ?1 AND path = ?2 AND trashed_at IS NULL", &args).ok()?;
    rows.first().map(|r| as_int(&r[0]))
}

/// A file opened from outside the library, as the viewer shows one: read now,
/// stored nowhere. Its id comes from its path and is negative, never one of the
/// library's.
pub fn loose(path: &Path) -> Option<Item> {
    let r = crate::library::read_file(None, crate::library::file_info(path)?)?;
    let m = r.meta;
    Some(Item {
        id: -1 - (crate::thumbs::fnv1a(path.as_os_str().as_encoded_bytes()) >> 2) as i64,
        path: path.to_string_lossy().into_owned(),
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        ext: media::ext_of(path),
        kind: r.kind.as_str().into(),
        size: r.file.size,
        mtime: r.file.mtime,
        taken_at: r.taken,
        date_source: r.date_source.into(),
        width: m.width,
        height: m.height,
        orientation: m.orientation.clamp(1, 8),
        duration_ms: r.duration_ms,
        make: m.make,
        model: m.model,
        lens: m.lens,
        focal_mm: m.focal_mm,
        f_number: m.f_number,
        exposure: m.exposure,
        iso: m.iso,
        lat: m.lat,
        lon: m.lon,
        alt: m.alt,
        ..Item::default()
    })
}

/// What a [`loose`] picture is drawn from.
pub fn loose_source(home: &Path, it: &Item) -> crate::thumbs::Source {
    let path = std::path::PathBuf::from(&it.path);
    crate::thumbs::Source {
        rel: crate::thumbs::cache_rel(home, &path),
        ext: it.ext.clone(),
        kind: if it.is_video() { media::Kind::Video } else { media::Kind::Photo },
        len: it.size.max(0) as u64,
        mtime: it.mtime,
        orientation: it.orientation,
        rotation: 0,
        duration_ms: it.duration_ms,
        path,
    }
}

/// The source of one item (the viewer, the editor).
pub fn source(db: &Db, uid: &str, home: &Path, id: i64) -> Option<crate::thumbs::Source> {
    sources(db, uid, home, &[id]).ok()?.into_iter().next().map(|(_, s)| s)
}

pub fn count(db: &Db, uid: &str, f: &Filter) -> Result<i64, AppError> {
    let mut args = Vec::new();
    let w = where_clause(db, uid, f, &mut args)?;
    let rows = db.query(&format!("SELECT COUNT(*) {FROM} WHERE {w}"), &args)?;
    Ok(rows.first().map(|r| as_int(&r[0])).unwrap_or(0))
}

/// Full records for a listing (the assistant's view), at most `limit`.
pub fn list_full(db: &Db, uid: &str, home: &Path, f: &Filter, limit: i64) -> Result<Vec<Item>, AppError> {
    let mut args = Vec::new();
    let w = where_clause(db, uid, f, &mut args)?;
    let sql = format!("SELECT {ITEM_COLS} {FROM} WHERE {w} ORDER BY {} LIMIT {}", order(f), limit.clamp(1, 5000));
    let rows = db.query(&sql, &args)?;
    let _ = home;
    Ok(rows.iter().map(|r| Item::from_row(r)).collect())
}

/* ── One item ────────────────────────────────────────────────── */

const ITEM_COLS: &str = "i.id, i.path, i.name, i.ext, i.kind, i.file_size, i.file_mtime, i.taken_at, i.date_source, \
    i.offset_min, i.width, i.height, i.orientation, i.rotation, i.duration_ms, i.make, i.model, i.lens, i.focal_mm, \
    i.f_number, i.exposure, i.iso, i.lat, i.lon, i.alt, i.place_key, i.favorite, i.added_at, i.trashed_at, \
    i.trash_path, i.offline, p.name, p.region, p.country";

fn real(v: &Value) -> Option<f64> {
    match v {
        Value::Null => None,
        Value::Int(i) => Some(*i as f64),
        Value::Text(s) => s.parse().ok(),
        Value::Blob(_) => None,
    }
}

#[derive(Debug, Clone, Default)]
pub struct Item {
    pub id: i64,
    pub path: String,
    pub name: String,
    pub ext: String,
    pub kind: String,
    pub size: i64,
    pub mtime: i64,
    pub taken_at: String,
    pub date_source: String,
    pub offset_min: Option<i64>,
    pub width: i64,
    pub height: i64,
    pub orientation: i64,
    pub rotation: i64,
    pub duration_ms: i64,
    pub make: String,
    pub model: String,
    pub lens: String,
    pub focal_mm: Option<f64>,
    pub f_number: Option<f64>,
    pub exposure: String,
    pub iso: Option<i64>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub alt: Option<f64>,
    pub place_key: String,
    pub favorite: bool,
    pub added_at: i64,
    pub trashed_at: Option<i64>,
    pub trash_path: Option<String>,
    pub offline: bool,
    pub place_name: String,
    pub place_region: String,
    pub place_country: String,
}

impl Item {
    fn from_row(r: &[Value]) -> Self {
        Item {
            id: as_int(&r[0]),
            path: as_text(&r[1]),
            name: as_text(&r[2]),
            ext: as_text(&r[3]),
            kind: as_text(&r[4]),
            size: as_int(&r[5]),
            mtime: as_int(&r[6]),
            taken_at: as_text(&r[7]),
            date_source: as_text(&r[8]),
            offset_min: match &r[9] { Value::Int(i) => Some(*i), _ => None },
            width: as_int(&r[10]),
            height: as_int(&r[11]),
            orientation: as_int(&r[12]).clamp(1, 8),
            rotation: as_int(&r[13]),
            duration_ms: as_int(&r[14]),
            make: as_text(&r[15]),
            model: as_text(&r[16]),
            lens: as_text(&r[17]),
            focal_mm: real(&r[18]),
            f_number: real(&r[19]),
            exposure: as_text(&r[20]),
            iso: match &r[21] { Value::Int(i) => Some(*i), _ => None },
            lat: real(&r[22]),
            lon: real(&r[23]),
            alt: real(&r[24]),
            place_key: as_text(&r[25]),
            favorite: as_int(&r[26]) != 0,
            added_at: as_int(&r[27]),
            trashed_at: match &r[28] { Value::Int(i) => Some(*i), _ => None },
            trash_path: as_opt_text(&r[29]),
            offline: as_int(&r[30]) != 0,
            place_name: as_opt_text(&r[31]).unwrap_or_default(),
            place_region: as_opt_text(&r[32]).unwrap_or_default(),
            place_country: as_opt_text(&r[33]).unwrap_or_default(),
        }
    }

    /// Where the bytes are now (the trash copy for a trashed item).
    pub fn file_path(&self) -> &str {
        self.trash_path.as_deref().filter(|_| self.trashed_at.is_some()).unwrap_or(&self.path)
    }

    pub fn is_video(&self) -> bool {
        self.kind == "video"
    }

    pub fn camera(&self) -> String {
        let make = self.make.trim();
        let model = self.model.trim();
        if model.to_lowercase().starts_with(&make.to_lowercase()) {
            model.to_string()
        } else {
            format!("{make} {model}").trim().to_string()
        }
    }

    pub fn place_label(&self) -> String {
        [self.place_name.as_str(), self.place_country.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Width and height as shown (orientation and rotation applied).
    pub fn shown_size(&self) -> (i64, i64) {
        let swap = meta::swaps_axes(self.orientation) ^ (self.rotation.rem_euclid(180) == 90);
        if swap { (self.height, self.width) } else { (self.width, self.height) }
    }

    /// The image the viewer shows, and the rotation it must still apply:
    /// the original when the webview paints it as stored (a JPEG, which the
    /// webview orients itself, or an unrotated PNG/WebP/GIF), otherwise a
    /// rendered preview with everything applied.
    pub fn display(&self) -> (String, i64) {
        if self.is_video() {
            return (format!("/api/photos/file/{}", self.id), 0);
        }
        let ext = self.ext.as_str();
        if media::browser_paints(ext) && (media::is_jpeg(ext) || self.orientation == 1) {
            (format!("/api/photos/file/{}?v={}", self.id, self.mtime), self.rotation.rem_euclid(360))
        } else {
            (format!("/api/photos/thumb/{}?size=2048&v={}-{}", self.id, self.mtime, self.rotation), 0)
        }
    }

    pub fn json(&self, home: &Path, albums: Vec<Json>) -> Json {
        let (w, h) = self.shown_size();
        let (display_url, display_rotation) = self.display();
        let home_rel = paths::home_relative(home, Path::new(&self.path));
        let editable = !self.is_video() && media::browser_paints(&self.ext) && home_rel.is_some() && self.trashed_at.is_none();
        json!({
            "id": self.id,
            "name": self.name,
            "path": paths::display(home, Path::new(&self.path)),
            "home_path": home_rel,
            "kind": self.kind,
            "ext": self.ext,
            "mime": media::mime_for(&self.ext),
            "size": self.size,
            "taken_at": self.taken_at,
            "date_source": self.date_source,
            "offset_min": self.offset_min,
            "width": w,
            "height": h,
            "orientation": self.orientation,
            "rotation": self.rotation,
            "duration_ms": self.duration_ms,
            "camera": self.camera(),
            "make": self.make,
            "model": self.model,
            "lens": self.lens,
            "focal_mm": self.focal_mm,
            "f_number": self.f_number,
            "exposure": self.exposure,
            "iso": self.iso,
            "lat": self.lat,
            "lon": self.lon,
            "alt": self.alt,
            "place": { "key": self.place_key, "name": self.place_name, "region": self.place_region, "country": self.place_country },
            "favorite": self.favorite,
            "added_at": self.added_at,
            "trashed": self.trashed_at.is_some(),
            "trashed_at": self.trashed_at,
            "offline": self.offline,
            "albums": albums,
            "thumb_url": format!("/api/photos/thumb/{}?size=512&v={}-{}", self.id, self.mtime, self.rotation),
            "file_url": format!("/api/photos/file/{}", self.id),
            "download_url": format!("/api/photos/file/{}?download=1", self.id),
            "display_url": display_url,
            "display_rotation": display_rotation,
            "can_rotate": !self.is_video() && self.trashed_at.is_none(),
            "can_edit": editable,
        })
    }

    /// The compact form the model reads.
    pub fn brief(&self) -> Json {
        let mut v = json!({
            "id": self.id,
            "name": self.name,
            "kind": self.kind,
            "taken_at": self.taken_at,
        });
        let place = self.place_label();
        if !place.is_empty() {
            v["place"] = json!(place);
        }
        let cam = self.camera();
        if !cam.is_empty() {
            v["camera"] = json!(cam);
        }
        if self.favorite {
            v["favorite"] = json!(true);
        }
        if self.is_video() {
            v["duration_s"] = json!(self.duration_ms / 1000);
        }
        v
    }
}

pub fn item(db: &Db, uid: &str, id: i64) -> Result<Option<Item>, AppError> {
    let rows = db.query(
        &format!("SELECT {ITEM_COLS} {FROM} WHERE i.user_id = ?1 AND i.id = ?2"),
        &[Value::text(uid), Value::Int(id)],
    )?;
    Ok(rows.first().map(|r| Item::from_row(r)))
}

pub fn require(db: &Db, uid: &str, id: i64) -> Result<Item, AppError> {
    item(db, uid, id)?.ok_or_else(|| AppError::NotFound("photo not found".into()))
}

pub fn item_albums(db: &Db, uid: &str, id: i64) -> Result<Vec<Json>, AppError> {
    Ok(db
        .query(
            "SELECT a.id, a.name FROM photos_album_items ai JOIN photos_albums a ON a.id = ai.album_id \
             WHERE a.user_id = ?1 AND ai.item_id = ?2 ORDER BY a.name COLLATE NOCASE",
            &[Value::text(uid), Value::Int(id)],
        )?
        .iter()
        .map(|r| json!({ "id": as_int(&r[0]), "name": as_text(&r[1]) }))
        .collect())
}

pub fn item_json(db: &Db, uid: &str, home: &Path, id: i64) -> Result<Json, AppError> {
    let it = require(db, uid, id)?;
    Ok(it.json(home, item_albums(db, uid, id)?))
}

/* ── Favourites ──────────────────────────────────────────────── */

pub fn set_favorite(db: &Db, uid: &str, ids: &[i64], on: bool) -> Result<usize, AppError> {
    let mut n = 0;
    for id in ids {
        n += db.execute(
            "UPDATE photos_items SET favorite = ?3 WHERE user_id = ?1 AND id = ?2",
            &[Value::text(uid), Value::Int(*id), Value::Int(i64::from(on))],
        )?;
    }
    Ok(n)
}

/* ── Albums ──────────────────────────────────────────────────── */

pub fn albums(db: &Db, uid: &str) -> Result<Vec<Json>, AppError> {
    let rows = db.query(
        "SELECT a.id, a.name, a.created_at, a.updated_at, \
           (SELECT COUNT(*) FROM photos_album_items ai JOIN photos_items i ON i.id = ai.item_id \
              WHERE ai.album_id = a.id AND i.trashed_at IS NULL), \
           COALESCE((SELECT i.id FROM photos_items i WHERE i.id = a.cover_id AND i.trashed_at IS NULL), \
             (SELECT i.id FROM photos_album_items ai JOIN photos_items i ON i.id = ai.item_id \
                WHERE ai.album_id = a.id AND i.trashed_at IS NULL ORDER BY i.taken_ts DESC LIMIT 1)), \
           a.cover_id \
         FROM photos_albums a WHERE a.user_id = ?1 ORDER BY a.updated_at DESC, a.name COLLATE NOCASE",
        &[Value::text(uid)],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            let cover = match &r[5] { Value::Int(i) => Some(*i), _ => None };
            json!({
                "id": as_int(&r[0]),
                "name": as_text(&r[1]),
                "created_at": as_int(&r[2]),
                "updated_at": as_int(&r[3]),
                "count": as_int(&r[4]),
                "cover_id": cover,
                "cover_chosen": matches!(r[6], Value::Int(_)),
                "cover_url": cover.map(|c| format!("/api/photos/thumb/{c}?size=512")),
            })
        })
        .collect())
}

/// An album by id or by name (exact, then partial, case-insensitive).
pub fn find_album(db: &Db, uid: &str, name_or_id: &str) -> Result<Option<(i64, String)>, AppError> {
    let rows = db.query("SELECT id, name FROM photos_albums WHERE user_id = ?1", &[Value::text(uid)])?;
    let list: Vec<(i64, String)> = rows.iter().map(|r| (as_int(&r[0]), as_text(&r[1]))).collect();
    let want = name_or_id.trim().to_lowercase();
    if let Ok(id) = want.parse::<i64>() {
        if let Some(a) = list.iter().find(|(i, _)| *i == id) {
            return Ok(Some(a.clone()));
        }
    }
    Ok(list
        .iter()
        .find(|(_, n)| n.to_lowercase() == want)
        .or_else(|| list.iter().find(|(_, n)| n.to_lowercase().contains(&want)))
        .cloned())
}

fn clean_name(name: &str) -> Result<String, AppError> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(120).collect();
    if n.is_empty() {
        return Err(AppError::BadRequest("album name required".into()));
    }
    Ok(n)
}

pub fn create_album(db: &Db, uid: &str, name: &str) -> Result<i64, AppError> {
    let name = clean_name(name)?;
    let now = now_secs();
    db.execute(
        "INSERT INTO photos_albums (user_id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
        &[Value::text(uid), Value::text(&name), Value::Int(now)],
    )?;
    let rows = db.query(
        "SELECT id FROM photos_albums WHERE user_id = ?1 ORDER BY id DESC LIMIT 1",
        &[Value::text(uid)],
    )?;
    crate::search::albums_changed(db, uid);
    Ok(rows.first().map(|r| as_int(&r[0])).unwrap_or(0))
}

fn own_album(db: &Db, uid: &str, id: i64) -> Result<String, AppError> {
    db.query("SELECT name FROM photos_albums WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::Int(id)])?
        .first()
        .map(|r| as_text(&r[0]))
        .ok_or_else(|| AppError::NotFound("album not found".into()))
}

pub fn rename_album(db: &Db, uid: &str, id: i64, name: &str) -> Result<(), AppError> {
    own_album(db, uid, id)?;
    db.execute(
        "UPDATE photos_albums SET name = ?3, updated_at = ?4 WHERE user_id = ?1 AND id = ?2",
        &[Value::text(uid), Value::Int(id), Value::text(clean_name(name)?), Value::Int(now_secs())],
    )?;
    crate::search::albums_changed(db, uid);
    Ok(())
}

pub fn delete_album(db: &Db, uid: &str, id: i64) -> Result<(), AppError> {
    own_album(db, uid, id)?;
    db.execute("DELETE FROM photos_album_items WHERE album_id = ?1", &[Value::Int(id)])?;
    db.execute("DELETE FROM photos_albums WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::Int(id)])?;
    crate::search::albums_changed(db, uid);
    Ok(())
}

/// Only the user's own items can go into an album.
fn own_ids(db: &Db, uid: &str, ids: &[i64]) -> Result<Vec<i64>, AppError> {
    let mut out = Vec::new();
    for id in ids.iter().take(10_000) {
        if !db.query("SELECT 1 FROM photos_items WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::Int(*id)])?.is_empty() {
            out.push(*id);
        }
    }
    Ok(out)
}

pub fn album_add(db: &Db, uid: &str, id: i64, items: &[i64]) -> Result<usize, AppError> {
    own_album(db, uid, id)?;
    let now = now_secs();
    let mut n = 0;
    db.execute("BEGIN", &[])?;
    for item in own_ids(db, uid, items)? {
        n += db.execute(
            "INSERT OR IGNORE INTO photos_album_items (album_id, item_id, added_at) VALUES (?1, ?2, ?3)",
            &[Value::Int(id), Value::Int(item), Value::Int(now)],
        )?;
    }
    db.execute("UPDATE photos_albums SET updated_at = ?2 WHERE id = ?1", &[Value::Int(id), Value::Int(now)])?;
    db.execute("COMMIT", &[])?;
    crate::search::albums_changed(db, uid);
    Ok(n)
}

pub fn album_remove(db: &Db, uid: &str, id: i64, items: &[i64]) -> Result<usize, AppError> {
    own_album(db, uid, id)?;
    let mut n = 0;
    for item in items {
        n += db.execute(
            "DELETE FROM photos_album_items WHERE album_id = ?1 AND item_id = ?2",
            &[Value::Int(id), Value::Int(*item)],
        )?;
        db.execute(
            "UPDATE photos_albums SET cover_id = NULL WHERE id = ?1 AND cover_id = ?2",
            &[Value::Int(id), Value::Int(*item)],
        )?;
    }
    db.execute("UPDATE photos_albums SET updated_at = ?2 WHERE id = ?1", &[Value::Int(id), Value::Int(now_secs())])?;
    crate::search::albums_changed(db, uid);
    Ok(n)
}

/// Choose an album's cover (`None` goes back to the newest photo). The cover
/// joins the album if it was not in it.
pub fn set_cover(db: &Db, uid: &str, id: i64, item: Option<i64>) -> Result<(), AppError> {
    own_album(db, uid, id)?;
    if let Some(item) = item {
        album_add(db, uid, id, &[item])?;
    }
    db.execute(
        "UPDATE photos_albums SET cover_id = ?3 WHERE user_id = ?1 AND id = ?2",
        &[Value::text(uid), Value::Int(id), item.map(Value::Int).unwrap_or(Value::Null)],
    )?;
    Ok(())
}

/* ── Places and cameras ──────────────────────────────────────── */

/// Every geotagged item (`[id, lat, lon]`) and the places they group into.
pub fn places(db: &Db, uid: &str) -> Result<Json, AppError> {
    let rows = db.query(
        "SELECT i.id, i.lat, i.lon, i.place_key, COALESCE(p.name, ''), COALESCE(p.country, ''), i.taken_ts \
         FROM photos_items i LEFT JOIN photos_places p ON p.cell = i.place_key \
         WHERE i.user_id = ?1 AND i.trashed_at IS NULL AND i.offline = 0 AND i.lat IS NOT NULL \
         AND i.lon IS NOT NULL ORDER BY i.taken_ts DESC LIMIT 100000",
        &[Value::text(uid)],
    )?;
    let mut points = Vec::with_capacity(rows.len());
    // Named places group by name and country; a location with no name yet
    // is its own group (its grid cell).
    struct Group { name: String, country: String, count: i64, latest: i64, lat: f64, lon: f64, cover: i64, keys: Vec<String> }
    let mut groups: Vec<Group> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for r in &rows {
        let (Some(lat), Some(lon)) = (real(&r[1]), real(&r[2])) else { continue };
        let id = as_int(&r[0]);
        points.push(json!([id, lat, lon]));
        let (key, name, country) = (as_text(&r[3]), as_text(&r[4]), as_text(&r[5]));
        let gkey = if name.is_empty() { format!("@{key}") } else { format!("{name}|{country}") };
        let gi = *index.entry(gkey).or_insert_with(|| {
            groups.push(Group { name: name.clone(), country: country.clone(), count: 0, latest: as_int(&r[6]), lat: 0.0, lon: 0.0, cover: id, keys: Vec::new() });
            groups.len() - 1
        });
        let g = &mut groups[gi];
        g.count += 1;
        g.lat += lat;
        g.lon += lon;
        if !g.keys.contains(&key) {
            g.keys.push(key);
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.count));
    let list: Vec<Json> = groups
        .iter()
        .take(500)
        .map(|g| {
            json!({
                "name": g.name,
                "country": g.country,
                "count": g.count,
                "latest": g.latest,
                "lat": g.lat / g.count as f64,
                "lon": g.lon / g.count as f64,
                "cover_id": g.cover,
                "keys": g.keys,
            })
        })
        .collect();
    Ok(json!({ "points": points, "places": list }))
}

pub fn cameras(db: &Db, uid: &str) -> Result<Vec<Json>, AppError> {
    Ok(db
        .query(
            "SELECT TRIM(make || ' ' || model), COUNT(*) FROM photos_items WHERE user_id = ?1 AND trashed_at IS NULL \
             AND (make <> '' OR model <> '') GROUP BY make, model ORDER BY COUNT(*) DESC LIMIT 100",
            &[Value::text(uid)],
        )?
        .iter()
        .map(|r| json!({ "name": as_text(&r[0]), "count": as_int(&r[1]) }))
        .collect())
}

/// Totals for the window and the assistant.
pub fn summary(db: &Db, uid: &str) -> Result<Json, AppError> {
    let r = db.query(
        "SELECT \
           SUM(CASE WHEN trashed_at IS NULL AND offline = 0 THEN 1 ELSE 0 END), \
           SUM(CASE WHEN trashed_at IS NULL AND offline = 0 AND kind = 'photo' THEN 1 ELSE 0 END), \
           SUM(CASE WHEN trashed_at IS NULL AND offline = 0 AND kind = 'video' THEN 1 ELSE 0 END), \
           SUM(CASE WHEN trashed_at IS NULL AND offline = 0 AND favorite = 1 THEN 1 ELSE 0 END), \
           SUM(CASE WHEN trashed_at IS NOT NULL THEN 1 ELSE 0 END), \
           SUM(CASE WHEN trashed_at IS NULL AND offline = 0 AND lat IS NOT NULL THEN 1 ELSE 0 END), \
           MIN(CASE WHEN trashed_at IS NULL THEN taken_at END), MAX(CASE WHEN trashed_at IS NULL THEN taken_at END), \
           SUM(CASE WHEN offline = 1 THEN 1 ELSE 0 END) \
         FROM photos_items WHERE user_id = ?1",
        &[Value::text(uid)],
    )?;
    let r = r.first().cloned().unwrap_or_default();
    let n = |i: usize| r.get(i).map(as_int).unwrap_or(0);
    let albums = db.query("SELECT COUNT(*) FROM photos_albums WHERE user_id = ?1", &[Value::text(uid)])?;
    Ok(json!({
        "items": n(0),
        "photos": n(1),
        "videos": n(2),
        "favorites": n(3),
        "trash": n(4),
        "geotagged": n(5),
        "first": r.get(6).and_then(as_opt_text),
        "last": r.get(7).and_then(as_opt_text),
        "offline": n(8),
        "albums": albums.first().map(|r| as_int(&r[0])).unwrap_or(0),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{self, fixtures, test_db};

    #[test]
    fn date_bounds() {
        assert_eq!(date_bound("2024", false), meta::wall_ts("2024-01-01 00:00:00"));
        assert_eq!(date_bound("2024", true), meta::wall_ts("2024-12-31 23:59:59"));
        assert_eq!(date_bound("2024-02", true), meta::wall_ts("2024-02-29 23:59:59"));
        assert_eq!(date_bound("2024-07-15", false), meta::wall_ts("2024-07-15 00:00:00"));
        assert_eq!(date_bound("junk", false), None);
    }

    #[test]
    fn listing_searching_albums_and_favourites() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let db = test_db::open(dir.path());
        let uid = "u-store";
        fixtures::jpeg(&home.join("Pictures/rome.jpg"), 20, 20, Some(("2025:07:15 10:00:00", 41.89, 12.49)));
        fixtures::jpeg(&home.join("Pictures/paris.jpg"), 20, 20, Some(("2024:05:01 09:00:00", 48.85, 2.35)));
        fixtures::jpeg(&home.join("Pictures/beach.jpg"), 20, 20, None);
        assert!(library::begin_scan(uid));
        library::scan(&db, uid, &home, false).unwrap();
        db.execute(
            "INSERT INTO photos_places (cell, lat, lon, name, region, country) VALUES ('41.90,12.50', 41.9, 12.5, 'Roma', 'Lazio', 'Italia')",
            &[],
        ).unwrap();
        let all = list(&db, uid, &Filter::default()).unwrap();
        assert_eq!(all.len(), 3);
        let id_of = |name: &str| -> i64 {
            as_int(&db.query("SELECT id FROM photos_items WHERE name = ?1", &[Value::text(name)]).unwrap()[0][0])
        };
        let rome = id_of("rome.jpg");
        // Newest first (beach.jpg has no date: its file time, today).
        assert_eq!(all[0][0].as_i64(), Some(id_of("beach.jpg")));
        assert_eq!(all[1][0].as_i64(), Some(rome));

        let f = Filter { place: Some("roma".into()), ..Default::default() };
        assert_eq!(list(&db, uid, &f).unwrap().len(), 1);
        let f = Filter { day: Some("07-15".into()), ..Default::default() };
        assert_eq!(list(&db, uid, &f).unwrap().len(), 1, "taken on this day of any year");
        let f = Filter { day: Some("7-15".into()), to: Some("2024".into()), ..Default::default() };
        assert!(list(&db, uid, &f).unwrap().is_empty(), "this day, but only before 2025");
        assert_eq!(month_day("02-29").as_deref(), Some("02-29"));
        assert!(month_day("13-01").is_none() && month_day("junk").is_none());
        let f = Filter { from: Some("2025-06-01".into()), to: Some("2025-08-31".into()), ..Default::default() };
        assert_eq!(list(&db, uid, &f).unwrap().len(), 1);
        let f = Filter { q: Some("canon 2024".into()), ..Default::default() };
        assert_eq!(list(&db, uid, &f).unwrap()[0][0].as_i64(), Some(id_of("paris.jpg")));
        let f = Filter { q: Some("italia".into()), ..Default::default() };
        assert_eq!(count(&db, uid, &f).unwrap(), 1);
        let f = Filter { camera: Some("EOS".into()), ..Default::default() };
        assert_eq!(count(&db, uid, &f).unwrap(), 2);

        let album = create_album(&db, uid, "Summer").unwrap();
        assert_eq!(album_add(&db, uid, album, &[rome, id_of("beach.jpg"), 9999]).unwrap(), 2);
        let f = Filter { album: Some("summ".into()), ..Default::default() };
        assert_eq!(count(&db, uid, &f).unwrap(), 2);
        let f = Filter { q: Some("summer".into()), ..Default::default() };
        assert_eq!(count(&db, uid, &f).unwrap(), 2);
        set_cover(&db, uid, album, Some(rome)).unwrap();
        let a = albums(&db, uid).unwrap();
        assert_eq!(a[0]["count"], 2);
        assert_eq!(a[0]["cover_id"].as_i64(), Some(rome));
        rename_album(&db, uid, album, "Estate").unwrap();
        assert_eq!(find_album(&db, uid, "estate").unwrap().unwrap().0, album);
        assert_eq!(album_remove(&db, uid, album, &[rome]).unwrap(), 1);
        assert_eq!(albums(&db, uid).unwrap()[0]["cover_chosen"], false);
        assert!(rename_album(&db, "other", album, "x").is_err());

        set_favorite(&db, uid, &[rome], true).unwrap();
        let f = Filter { view: Some("favorites".into()), ..Default::default() };
        assert_eq!(count(&db, uid, &f).unwrap(), 1);

        let it = require(&db, uid, rome).unwrap();
        assert_eq!(it.place_label(), "Roma, Italia");
        assert_eq!(it.camera(), "Canon EOS R6");
        let j = it.json(&home, vec![]);
        assert_eq!(j["home_path"], "Pictures/rome.jpg");
        assert_eq!(j["can_edit"], true);
        let p = places(&db, uid).unwrap();
        assert_eq!(p["points"].as_array().unwrap().len(), 2);
        assert_eq!(summary(&db, uid).unwrap()["geotagged"], 2);
        delete_album(&db, uid, album).unwrap();
        assert!(albums(&db, uid).unwrap().is_empty());
    }
}
