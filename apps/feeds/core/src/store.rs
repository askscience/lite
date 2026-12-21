//! The feeds store: every read and write of the plugin's tables, shared by
//! the REST routes, the agent tools and the background refresher, so the
//! window and the assistant always see the same behaviour.
//!
//! All access goes through the SDK's synchronous [`Db`] on the plugin's
//! runtime thread. The FTS index is maintained here; without FTS5 search
//! falls back to LIKE.

use chrono::{DateTime, Utc};
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_opt_text, as_text};

use crate::html;
use crate::parse::{self, ParsedFeed};

/// Where the window loads proxied images from.
pub const IMAGE_PROXY: &str = "/api/feeds/img?u=";

pub fn now_iso() -> String {
    iso(Utc::now())
}

pub fn iso(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn real(v: &Value) -> f64 {
    match v {
        Value::Int(n) => *n as f64,
        Value::Text(s) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn t(s: impl Into<String>) -> Value {
    Value::text(s)
}

fn begin(db: &Db) {
    let _ = db.execute("BEGIN", &[]);
}

fn commit(db: &Db) {
    let _ = db.execute("COMMIT", &[]);
}

/* ── Settings ───────────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub refresh_minutes: i64,
    pub keep_days: i64,
    pub keep_items: i64,
    pub speed: f64,
    pub mark_on_scroll: bool,
    pub proxy_images: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { refresh_minutes: 30, keep_days: 30, keep_items: 300, speed: 1.0, mark_on_scroll: true, proxy_images: true }
    }
}

impl Settings {
    pub fn json(&self) -> Json {
        json!({
            "refresh_minutes": self.refresh_minutes,
            "keep_days": self.keep_days,
            "keep_items": self.keep_items,
            "speed": self.speed,
            "mark_on_scroll": self.mark_on_scroll,
            "proxy_images": self.proxy_images,
        })
    }
}

pub const REFRESH_CHOICES: &[i64] = &[15, 30, 60, 120, 360, 720, 1440];

pub fn settings(db: &Db, uid: &str) -> Settings {
    let rows = db
        .query(
            "SELECT refresh_minutes, keep_days, keep_items, speed, mark_on_scroll, proxy_images FROM feeds_settings WHERE user_id = ?1",
            &[t(uid)],
        )
        .unwrap_or_default();
    match rows.first() {
        Some(r) => Settings {
            refresh_minutes: as_int(&r[0]).max(5),
            keep_days: as_int(&r[1]).max(1),
            keep_items: as_int(&r[2]).max(10),
            speed: real(&r[3]).clamp(0.5, 3.0),
            mark_on_scroll: as_int(&r[4]) != 0,
            proxy_images: as_int(&r[5]) != 0,
        },
        None => Settings::default(),
    }
}

#[derive(Debug, Default, Clone)]
pub struct SettingsPatch {
    pub refresh_minutes: Option<i64>,
    pub keep_days: Option<i64>,
    pub keep_items: Option<i64>,
    pub speed: Option<f64>,
    pub mark_on_scroll: Option<bool>,
    pub proxy_images: Option<bool>,
}

pub fn save_settings(db: &Db, uid: &str, p: &SettingsPatch) -> Result<Settings, AppError> {
    let cur = settings(db, uid);
    let next = Settings {
        refresh_minutes: p.refresh_minutes.unwrap_or(cur.refresh_minutes).clamp(5, 1440),
        keep_days: p.keep_days.unwrap_or(cur.keep_days).clamp(1, 3650),
        keep_items: p.keep_items.unwrap_or(cur.keep_items).clamp(10, 5000),
        speed: p.speed.unwrap_or(cur.speed).clamp(0.5, 3.0),
        mark_on_scroll: p.mark_on_scroll.unwrap_or(cur.mark_on_scroll),
        proxy_images: p.proxy_images.unwrap_or(cur.proxy_images),
    };
    db.execute(
        "INSERT INTO feeds_settings (user_id, refresh_minutes, keep_days, keep_items, speed, mark_on_scroll, proxy_images) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(user_id) DO UPDATE SET refresh_minutes = ?2, keep_days = ?3, \
         keep_items = ?4, speed = ?5, mark_on_scroll = ?6, proxy_images = ?7",
        &[
            t(uid),
            Value::Int(next.refresh_minutes),
            Value::Int(next.keep_days),
            Value::Int(next.keep_items),
            t(format!("{}", next.speed)),
            Value::Int(next.mark_on_scroll as i64),
            Value::Int(next.proxy_images as i64),
        ],
    )?;
    if p.refresh_minutes.is_some() && next.refresh_minutes < cur.refresh_minutes {
        // A shorter interval applies now, not after the old one runs out.
        let due = iso(Utc::now() + chrono::Duration::minutes(next.refresh_minutes));
        db.execute(
            "UPDATE feeds_feeds SET next_fetch_at = ?2 WHERE user_id = ?1 AND error_count = 0 AND next_fetch_at > ?2",
            &[t(uid), t(due)],
        )?;
    }
    Ok(next)
}

/* ── Folders ────────────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub position: i64,
}

impl Folder {
    pub fn json(&self) -> Json {
        json!({ "folder_id": self.id, "name": self.name, "position": self.position })
    }
}

pub fn folders(db: &Db, uid: &str) -> Result<Vec<Folder>, AppError> {
    Ok(db
        .query("SELECT id, name, position FROM feeds_folders WHERE user_id = ?1 ORDER BY position, name COLLATE NOCASE", &[t(uid)])?
        .iter()
        .map(|r| Folder { id: as_text(&r[0]), name: as_text(&r[1]), position: as_int(&r[2]) })
        .collect())
}

/// The folder called `name` (case-insensitive), created when missing.
pub fn folder_named(db: &Db, uid: &str, name: &str) -> Result<Option<Folder>, AppError> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    let all = folders(db, uid)?;
    if let Some(f) = all.iter().find(|f| f.name.eq_ignore_ascii_case(name) || f.id == name) {
        return Ok(Some(f.clone()));
    }
    let f = Folder { id: uuid::Uuid::new_v4().to_string(), name: name.chars().take(80).collect(), position: all.len() as i64 };
    db.execute("INSERT INTO feeds_folders (id, user_id, name, position) VALUES (?1, ?2, ?3, ?4)", &[t(&f.id), t(uid), t(&f.name), Value::Int(f.position)])?;
    Ok(Some(f))
}

pub fn rename_folder(db: &Db, uid: &str, id: &str, name: &str) -> Result<(), AppError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("name required".into()));
    }
    let n = db.execute("UPDATE feeds_folders SET name = ?3 WHERE id = ?1 AND user_id = ?2", &[t(id), t(uid), t(name)])?;
    if n == 0 {
        return Err(AppError::NotFound("folder not found".into()));
    }
    Ok(())
}

/// Remove a folder; its feeds move to the top level.
pub fn delete_folder(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    db.execute("UPDATE feeds_feeds SET folder_id = NULL WHERE folder_id = ?1 AND user_id = ?2", &[t(id), t(uid)])?;
    db.execute("DELETE FROM feeds_folders WHERE id = ?1 AND user_id = ?2", &[t(id), t(uid)])?;
    Ok(())
}

/* ── Feeds ──────────────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Feed {
    pub id: String,
    pub user_id: String,
    pub url: String,
    pub site_url: String,
    pub title: String,
    pub custom_title: String,
    pub description: String,
    pub icon_url: String,
    pub folder_id: Option<String>,
    pub kind: String,
    pub language: String,
    pub etag: String,
    pub last_modified: String,
    pub last_fetch_at: Option<String>,
    pub last_ok_at: Option<String>,
    pub next_fetch_at: Option<String>,
    pub error: String,
    pub error_count: i64,
    pub notify: bool,
    pub full_text: bool,
    pub keep_days: i64,
    pub keep_items: i64,
}

const FEED_COLS: &str = "id, user_id, url, site_url, title, custom_title, description, icon_url, folder_id, kind, language, etag, \
    last_modified, last_fetch_at, last_ok_at, next_fetch_at, error, error_count, notify, full_text, keep_days, keep_items";

impl Feed {
    fn from_row(r: &[Value]) -> Feed {
        Feed {
            id: as_text(&r[0]),
            user_id: as_text(&r[1]),
            url: as_text(&r[2]),
            site_url: as_text(&r[3]),
            title: as_text(&r[4]),
            custom_title: as_text(&r[5]),
            description: as_text(&r[6]),
            icon_url: as_text(&r[7]),
            folder_id: as_opt_text(&r[8]),
            kind: as_text(&r[9]),
            language: as_text(&r[10]),
            etag: as_text(&r[11]),
            last_modified: as_text(&r[12]),
            last_fetch_at: as_opt_text(&r[13]),
            last_ok_at: as_opt_text(&r[14]),
            next_fetch_at: as_opt_text(&r[15]),
            error: as_text(&r[16]),
            error_count: as_int(&r[17]),
            notify: as_int(&r[18]) != 0,
            full_text: as_int(&r[19]) != 0,
            keep_days: as_int(&r[20]),
            keep_items: as_int(&r[21]),
        }
    }

    pub fn display_title(&self) -> String {
        if !self.custom_title.trim().is_empty() {
            return self.custom_title.clone();
        }
        if !self.title.trim().is_empty() {
            return self.title.clone();
        }
        url::Url::parse(&self.url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| self.url.clone())
    }

    pub fn json(&self, unread: i64, total: i64) -> Json {
        json!({
            "feed_id": self.id,
            "url": self.url,
            "site_url": self.site_url,
            "title": self.display_title(),
            "feed_title": self.title,
            "custom_title": self.custom_title,
            "description": self.description,
            "icon_url": self.icon_url,
            "folder_id": self.folder_id,
            "kind": self.kind,
            "language": self.language,
            "last_ok_at": self.last_ok_at,
            "last_fetch_at": self.last_fetch_at,
            "next_fetch_at": self.next_fetch_at,
            "error": self.error,
            "error_count": self.error_count,
            "notify": self.notify,
            "full_text": self.full_text,
            "keep_days": self.keep_days,
            "keep_items": self.keep_items,
            "unread": unread,
            "total": total,
        })
    }
}

pub fn feeds(db: &Db, uid: &str) -> Result<Vec<Feed>, AppError> {
    Ok(db
        .query(&format!("SELECT {FEED_COLS} FROM feeds_feeds WHERE user_id = ?1 ORDER BY COALESCE(NULLIF(custom_title, ''), title) COLLATE NOCASE"), &[t(uid)])?
        .iter()
        .map(|r| Feed::from_row(r))
        .collect())
}

pub fn feed(db: &Db, uid: &str, id: &str) -> Result<Feed, AppError> {
    db.query(&format!("SELECT {FEED_COLS} FROM feeds_feeds WHERE id = ?1 AND user_id = ?2"), &[t(id), t(uid)])?
        .first()
        .map(|r| Feed::from_row(r))
        .ok_or_else(|| AppError::NotFound("feed not found".into()))
}

/// A feed by id, exact URL, or title (exact, then substring).
pub fn resolve_feed(db: &Db, uid: &str, key: &str) -> Result<Feed, AppError> {
    let key = key.trim();
    if let Ok(f) = feed(db, uid, key) {
        return Ok(f);
    }
    let all = feeds(db, uid)?;
    let lower = key.to_lowercase();
    let host = |u: &str| url::Url::parse(u).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()));
    all.iter()
        .find(|f| f.url == key || f.site_url == key)
        .or_else(|| all.iter().find(|f| f.display_title().to_lowercase() == lower))
        .or_else(|| all.iter().find(|f| f.display_title().to_lowercase().contains(&lower)))
        .or_else(|| {
            let h = host(key).unwrap_or_else(|| lower.trim_start_matches("www.").to_string());
            all.iter().find(|f| host(&f.url).as_deref() == Some(h.as_str()) || host(&f.site_url).as_deref() == Some(h.as_str()))
        })
        .cloned()
        .ok_or_else(|| AppError::NotFound(format!("no subscription matches \"{key}\" (see feeds_list)")))
}

pub fn feed_by_url(db: &Db, uid: &str, url: &str) -> Option<Feed> {
    db.query(&format!("SELECT {FEED_COLS} FROM feeds_feeds WHERE user_id = ?1 AND url = ?2"), &[t(uid), t(url)])
        .ok()?
        .first()
        .map(|r| Feed::from_row(r))
}

/// Unread and total item counts per feed.
pub fn feed_counts(db: &Db, uid: &str) -> Result<std::collections::HashMap<String, (i64, i64)>, AppError> {
    Ok(db
        .query("SELECT feed_id, SUM(CASE WHEN read = 0 THEN 1 ELSE 0 END), COUNT(*) FROM feeds_items WHERE user_id = ?1 GROUP BY feed_id", &[t(uid)])?
        .iter()
        .map(|r| (as_text(&r[0]), (as_int(&r[1]), as_int(&r[2]))))
        .collect())
}

/// Counts for the smart views.
pub fn view_counts(db: &Db, uid: &str) -> Result<Json, AppError> {
    let r = db.query(
        "SELECT SUM(CASE WHEN read = 0 THEN 1 ELSE 0 END), SUM(starred), \
         SUM(CASE WHEN enclosure_url != '' AND played = 0 THEN 1 ELSE 0 END), \
         SUM(CASE WHEN queue_pos IS NOT NULL THEN 1 ELSE 0 END), \
         SUM(CASE WHEN download_state != '' THEN 1 ELSE 0 END), COUNT(*) FROM feeds_items WHERE user_id = ?1",
        &[t(uid)],
    )?;
    let r = r.first().cloned().unwrap_or_default();
    let g = |i: usize| r.get(i).map(as_int).unwrap_or(0);
    Ok(json!({ "unread": g(0), "starred": g(1), "podcasts": g(2), "queue": g(3), "downloads": g(4), "all": g(5) }))
}

pub struct NewFeed<'a> {
    pub url: &'a str,
    pub folder_id: Option<String>,
    pub title: Option<String>,
}

/// Add a subscription from a freshly fetched and parsed document.
pub fn insert_feed(db: &Db, uid: &str, nf: &NewFeed<'_>, parsed: &ParsedFeed, etag: &str, last_modified: &str) -> Result<Feed, AppError> {
    if let Some(existing) = feed_by_url(db, uid, nf.url) {
        return Ok(existing);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_iso();
    let refresh = settings(db, uid).refresh_minutes;
    let next = iso(Utc::now() + chrono::Duration::minutes(refresh));
    db.execute(
        "INSERT INTO feeds_feeds (id, user_id, url, site_url, title, custom_title, description, icon_url, folder_id, kind, language, \
         etag, last_modified, last_fetch_at, last_ok_at, next_fetch_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14, ?15)",
        &[
            t(&id),
            t(uid),
            t(nf.url),
            t(&parsed.site_url),
            t(&parsed.title),
            t(nf.title.clone().unwrap_or_default()),
            t(html::truncate(&parsed.description, 400)),
            t(&parsed.icon),
            nf.folder_id.clone().map(Value::Text).unwrap_or(Value::Null),
            t(if parsed.is_podcast() { "podcast" } else { "news" }),
            t(&parsed.language),
            t(etag),
            t(last_modified),
            t(&now),
            t(next),
        ],
    )?;
    let f = feed(db, uid, &id)?;
    merge_items(db, &f, parsed, false)?;
    Ok(f)
}

#[derive(Debug, Default, Clone)]
pub struct FeedPatch {
    pub title: Option<String>,
    /// Some(None) = top level.
    pub folder_id: Option<Option<String>>,
    pub notify: Option<bool>,
    pub full_text: Option<bool>,
    pub keep_days: Option<i64>,
    pub keep_items: Option<i64>,
    pub url: Option<String>,
}

pub fn update_feed(db: &Db, uid: &str, id: &str, p: &FeedPatch) -> Result<Feed, AppError> {
    let f = feed(db, uid, id)?;
    let folder = match &p.folder_id {
        Some(Some(fid)) if !fid.is_empty() => {
            if !folders(db, uid)?.iter().any(|x| &x.id == fid) {
                return Err(AppError::NotFound("folder not found".into()));
            }
            Some(fid.clone())
        }
        Some(_) => None,
        None => f.folder_id.clone(),
    };
    db.execute(
        "UPDATE feeds_feeds SET custom_title = ?3, folder_id = ?4, notify = ?5, full_text = ?6, keep_days = ?7, keep_items = ?8, url = ?9 \
         WHERE id = ?1 AND user_id = ?2",
        &[
            t(id),
            t(uid),
            t(p.title.clone().map(|s| s.trim().chars().take(200).collect()).unwrap_or(f.custom_title.clone())),
            folder.map(Value::Text).unwrap_or(Value::Null),
            Value::Int(p.notify.unwrap_or(f.notify) as i64),
            Value::Int(p.full_text.unwrap_or(f.full_text) as i64),
            Value::Int(p.keep_days.unwrap_or(f.keep_days).clamp(0, 3650)),
            Value::Int(p.keep_items.unwrap_or(f.keep_items).clamp(0, 5000)),
            t(p.url.clone().filter(|u| !u.trim().is_empty()).unwrap_or(f.url.clone())),
        ],
    )?;
    feed(db, uid, id)
}

/// Remove a subscription and its items. Returns the paths of downloaded
/// episodes (the caller deletes the files).
pub fn delete_feed(db: &Db, uid: &str, id: &str) -> Result<Vec<String>, AppError> {
    let f = feed(db, uid, id)?;
    let files: Vec<String> = db
        .query("SELECT download_path FROM feeds_items WHERE feed_id = ?1 AND download_path != ''", &[t(&f.id)])?
        .iter()
        .map(|r| as_text(&r[0]))
        .collect();
    begin(db);
    if fts_enabled(db) {
        let _ = db.execute("DELETE FROM feeds_items_fts WHERE item_id IN (SELECT id FROM feeds_items WHERE feed_id = ?1)", &[t(&f.id)]);
    }
    let _ = db.execute("DELETE FROM feeds_items WHERE feed_id = ?1", &[t(&f.id)]);
    let _ = db.execute("DELETE FROM feeds_gone WHERE feed_id = ?1", &[t(&f.id)]);
    let _ = db.execute("DELETE FROM feeds_feeds WHERE id = ?1", &[t(&f.id)]);
    commit(db);
    Ok(files)
}

/// Feeds due for a refresh, over every user.
pub fn due_feeds(db: &Db, limit: i64) -> Result<Vec<Feed>, AppError> {
    Ok(db
        .query(
            &format!("SELECT {FEED_COLS} FROM feeds_feeds WHERE next_fetch_at IS NULL OR next_fetch_at <= ?1 ORDER BY next_fetch_at LIMIT ?2"),
            &[t(now_iso()), Value::Int(limit)],
        )?
        .iter()
        .map(|r| Feed::from_row(r))
        .collect())
}

/// The soonest scheduled refresh, if any.
pub fn next_due(db: &Db) -> Option<DateTime<Utc>> {
    let r = db.query("SELECT MIN(next_fetch_at) FROM feeds_feeds", &[]).ok()?;
    let s = as_opt_text(r.first()?.first()?)?;
    DateTime::parse_from_rfc3339(&s).ok().map(|d| d.with_timezone(&Utc))
}

/// Make feeds due now (a manual refresh).
pub fn make_due(db: &Db, uid: &str, feed_id: Option<&str>) -> Result<usize, AppError> {
    let now = now_iso();
    match feed_id {
        Some(id) => db.execute("UPDATE feeds_feeds SET next_fetch_at = ?3 WHERE id = ?1 AND user_id = ?2", &[t(id), t(uid), t(now)]),
        None => db.execute("UPDATE feeds_feeds SET next_fetch_at = ?2 WHERE user_id = ?1", &[t(uid), t(now)]),
    }
}

/// Backoff after `errors` consecutive failures: the interval doubles, capped
/// at a day.
pub fn backoff_minutes(refresh: i64, errors: i64) -> i64 {
    let factor = 1i64 << errors.clamp(0, 6);
    (refresh * factor).min(24 * 60)
}

pub fn record_not_modified(db: &Db, f: &Feed) -> Result<(), AppError> {
    let refresh = settings(db, &f.user_id).refresh_minutes;
    let now = Utc::now();
    db.execute(
        "UPDATE feeds_feeds SET last_fetch_at = ?2, last_ok_at = ?2, next_fetch_at = ?3, error = '', error_count = 0 WHERE id = ?1",
        &[t(&f.id), t(iso(now)), t(iso(now + chrono::Duration::minutes(refresh)))],
    )?;
    Ok(())
}

pub fn record_error(db: &Db, f: &Feed, error: &str, retry_after: Option<i64>) -> Result<(), AppError> {
    let refresh = settings(db, &f.user_id).refresh_minutes;
    let errors = f.error_count + 1;
    let mut wait = backoff_minutes(refresh, errors);
    if let Some(ra) = retry_after {
        wait = wait.max((ra + 59) / 60);
    }
    let now = Utc::now();
    db.execute(
        "UPDATE feeds_feeds SET last_fetch_at = ?2, next_fetch_at = ?3, error = ?4, error_count = ?5 WHERE id = ?1",
        &[t(&f.id), t(iso(now)), t(iso(now + chrono::Duration::minutes(wait))), t(html::truncate(error, 300)), Value::Int(errors)],
    )?;
    Ok(())
}

/// Store a successful fetch: feed metadata, validators and the items.
/// Returns the ids of the new items.
pub fn record_fetch(db: &Db, f: &Feed, parsed: &ParsedFeed, etag: &str, last_modified: &str) -> Result<Vec<String>, AppError> {
    let refresh = settings(db, &f.user_id).refresh_minutes;
    let now = Utc::now();
    db.execute(
        "UPDATE feeds_feeds SET title = ?2, site_url = ?3, description = ?4, icon_url = CASE WHEN ?5 = '' THEN icon_url ELSE ?5 END, \
         kind = ?6, language = ?7, etag = ?8, last_modified = ?9, last_fetch_at = ?10, last_ok_at = ?10, next_fetch_at = ?11, \
         error = '', error_count = 0 WHERE id = ?1",
        &[
            t(&f.id),
            t(if parsed.title.is_empty() { f.title.clone() } else { parsed.title.clone() }),
            t(if parsed.site_url.is_empty() { f.site_url.clone() } else { parsed.site_url.clone() }),
            t(html::truncate(&parsed.description, 400)),
            t(&parsed.icon),
            t(if parsed.is_podcast() { "podcast" } else { "news" }),
            t(&parsed.language),
            t(etag),
            t(last_modified),
            t(iso(now)),
            t(iso(now + chrono::Duration::minutes(refresh))),
        ],
    )?;
    let fresh = merge_items(db, f, parsed, f.notify)?;
    prune(db, &f.user_id, Some(&f.id))?;
    Ok(fresh)
}

/// Insert the items not seen before (and refresh the text of known ones).
/// Items older than the retention window arrive already read.
pub fn merge_items(db: &Db, f: &Feed, parsed: &ParsedFeed, notify: bool) -> Result<Vec<String>, AppError> {
    let s = settings(db, &f.user_id);
    let keep_days = if f.keep_days > 0 { f.keep_days } else { s.keep_days };
    let old = Utc::now() - chrono::Duration::days(keep_days);
    let fetched = Utc::now();
    let fts = fts_enabled(db);
    let mut fresh = Vec::new();
    begin(db);
    for (idx, it) in parsed.items.iter().enumerate() {
        let gone = db
            .query("SELECT 1 FROM feeds_gone WHERE feed_id = ?1 AND guid = ?2", &[t(&f.id), t(&it.guid)])
            .map(|r| !r.is_empty())
            .unwrap_or(false);
        if gone {
            continue;
        }
        let existing = db.query("SELECT id FROM feeds_items WHERE feed_id = ?1 AND guid = ?2", &[t(&f.id), t(&it.guid)])?;
        let (enc_url, enc_type, enc_len) = it
            .enclosure
            .as_ref()
            .filter(|e| parse::is_media(&e.mime, &e.url))
            .map(|e| (e.url.clone(), e.mime.clone(), e.length))
            .unwrap_or_default();
        if let Some(row) = existing.first() {
            let id = as_text(&row[0]);
            db.execute(
                "UPDATE feeds_items SET title = ?2, url = ?3, author = ?4, summary = ?5, content = ?6, image_url = ?7, \
                 enclosure_url = ?8, enclosure_type = ?9, enclosure_length = ?10, duration = CASE WHEN ?11 > 0 THEN ?11 ELSE duration END WHERE id = ?1",
                &[
                    t(&id), t(&it.title), t(&it.url), t(&it.author), t(&it.summary), t(&it.content), t(&it.image),
                    t(enc_url), t(enc_type), Value::Int(enc_len), Value::Int(it.duration),
                ],
            )?;
            if fts {
                index_item(db, &id, &f.user_id, &it.title, &item_text(&it.summary, &it.content, ""))?;
            }
            continue;
        }
        let id = uuid::Uuid::new_v4().to_string();
        // Undated items keep the feed's order: newer first.
        let sort = it.published.unwrap_or_else(|| fetched - chrono::Duration::seconds(idx as i64));
        let is_old = sort < old;
        db.execute(
            "INSERT INTO feeds_items (id, user_id, feed_id, guid, url, title, author, summary, content, image_url, published_at, sort_at, \
             read, read_at, enclosure_url, enclosure_type, enclosure_length, duration, notified) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            &[
                t(&id),
                t(&f.user_id),
                t(&f.id),
                t(&it.guid),
                t(&it.url),
                t(&it.title),
                t(&it.author),
                t(&it.summary),
                t(&it.content),
                t(&it.image),
                it.published.map(|d| t(iso(d))).unwrap_or(Value::Null),
                t(iso(sort)),
                Value::Int(is_old as i64),
                if is_old { t(iso(fetched)) } else { Value::Null },
                t(enc_url),
                t(enc_type),
                Value::Int(enc_len),
                Value::Int(it.duration),
                Value::Int(if notify && !is_old { 0 } else { 1 }),
            ],
        )?;
        if fts {
            index_item(db, &id, &f.user_id, &it.title, &item_text(&it.summary, &it.content, ""))?;
        }
        if !is_old {
            fresh.push(id);
        }
    }
    commit(db);
    Ok(fresh)
}

/// Apply retention: read, unstarred, unqueued, undownloaded items older than
/// the window go, and every feed keeps at most its item cap. Podcast feeds
/// keep their back catalogue (only the cap applies).
pub fn prune(db: &Db, uid: &str, feed_id: Option<&str>) -> Result<usize, AppError> {
    let s = settings(db, uid);
    let list: Vec<Feed> = match feed_id {
        Some(id) => vec![feed(db, uid, id)?],
        None => feeds(db, uid)?,
    };
    let keepable = "starred = 0 AND queue_pos IS NULL AND download_state = '' AND (position = 0 OR played = 1)";
    let mut removed = 0;
    for f in list {
        let days = if f.keep_days > 0 { f.keep_days } else { s.keep_days };
        let cap = if f.keep_items > 0 { f.keep_items } else { s.keep_items };
        let cutoff = iso(Utc::now() - chrono::Duration::days(days));
        let mut doomed: Vec<(String, String)> = Vec::new();
        if f.kind != "podcast" {
            doomed.extend(
                db.query(
                    &format!("SELECT id, guid FROM feeds_items WHERE feed_id = ?1 AND read = 1 AND sort_at < ?2 AND {keepable}"),
                    &[t(&f.id), t(&cutoff)],
                )?
                .iter()
                .map(|r| (as_text(&r[0]), as_text(&r[1]))),
            );
        }
        doomed.extend(
            db.query(
                &format!(
                    "SELECT id, guid FROM feeds_items WHERE feed_id = ?1 AND {keepable} AND id NOT IN \
                     (SELECT id FROM feeds_items WHERE feed_id = ?1 ORDER BY sort_at DESC LIMIT ?2)"
                ),
                &[t(&f.id), Value::Int(cap)],
            )?
            .iter()
            .map(|r| (as_text(&r[0]), as_text(&r[1]))),
        );
        doomed.sort();
        doomed.dedup();
        if doomed.is_empty() {
            continue;
        }
        let fts = fts_enabled(db);
        begin(db);
        for (id, guid) in &doomed {
            let _ = db.execute("INSERT OR IGNORE INTO feeds_gone (feed_id, guid) VALUES (?1, ?2)", &[t(&f.id), t(guid)]);
            let _ = db.execute("DELETE FROM feeds_items WHERE id = ?1", &[t(id)]);
            if fts {
                let _ = db.execute("DELETE FROM feeds_items_fts WHERE item_id = ?1", &[t(id)]);
            }
        }
        commit(db);
        removed += doomed.len();
    }
    let half_year = iso(Utc::now() - chrono::Duration::days(180));
    let _ = db.execute("DELETE FROM feeds_gone WHERE gone_at < ?1", &[t(half_year)]);
    Ok(removed)
}

/* ── Search index ───────────────────────────────────────────── */

pub fn fts_enabled(db: &Db) -> bool {
    db.query("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'feeds_items_fts'", &[])
        .map(|r| !r.is_empty())
        .unwrap_or(false)
}

fn item_text(summary: &str, content: &str, full: &str) -> String {
    let body = if !full.is_empty() {
        full
    } else if content.len() > summary.len() {
        content
    } else {
        summary
    };
    html::truncate(&html::to_text(body), 20_000)
}

fn index_item(db: &Db, id: &str, uid: &str, title: &str, body: &str) -> Result<(), AppError> {
    db.execute("DELETE FROM feeds_items_fts WHERE item_id = ?1", &[t(id)])?;
    db.execute("INSERT INTO feeds_items_fts (item_id, user_id, title, body) VALUES (?1, ?2, ?3, ?4)", &[t(id), t(uid), t(title), t(body)])?;
    Ok(())
}

/// Quote every word for FTS5 and make the last one a prefix.
pub fn fts_query(q: &str) -> Option<String> {
    let words: Vec<String> = q
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')' | ':' | '*' | '^' | '-' | '+'))
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"", w.replace('"', "")))
        .collect();
    if words.is_empty() {
        return None;
    }
    Some(format!("{}*", words.join(" ")))
}

/* ── Items ──────────────────────────────────────────────────── */

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub feed_id: String,
    pub guid: String,
    pub url: String,
    pub title: String,
    pub author: String,
    pub summary: String,
    pub content: String,
    pub full_content: String,
    pub image_url: String,
    pub published_at: Option<String>,
    pub sort_at: String,
    pub read: bool,
    pub starred: bool,
    pub enclosure_url: String,
    pub enclosure_type: String,
    pub enclosure_length: i64,
    pub duration: i64,
    pub position: f64,
    pub played: bool,
    pub download_path: String,
    pub download_state: String,
    pub download_progress: f64,
    pub queue_pos: Option<i64>,
    pub feed_title: String,
    pub feed_icon: String,
    pub feed_site: String,
}

const ITEM_COLS: &str = "i.id, i.feed_id, i.guid, i.url, i.title, i.author, i.summary, i.content, i.full_content, i.image_url, \
    i.published_at, i.sort_at, i.read, i.starred, i.enclosure_url, i.enclosure_type, i.enclosure_length, i.duration, i.position, \
    i.played, i.download_path, i.download_state, i.download_progress, i.queue_pos, \
    COALESCE(NULLIF(f.custom_title, ''), f.title), f.icon_url, f.site_url";

impl Item {
    fn from_row(r: &[Value]) -> Item {
        Item {
            id: as_text(&r[0]),
            feed_id: as_text(&r[1]),
            guid: as_text(&r[2]),
            url: as_text(&r[3]),
            title: as_text(&r[4]),
            author: as_text(&r[5]),
            summary: as_text(&r[6]),
            content: as_text(&r[7]),
            full_content: as_text(&r[8]),
            image_url: as_text(&r[9]),
            published_at: as_opt_text(&r[10]),
            sort_at: as_text(&r[11]),
            read: as_int(&r[12]) != 0,
            starred: as_int(&r[13]) != 0,
            enclosure_url: as_text(&r[14]),
            enclosure_type: as_text(&r[15]),
            enclosure_length: as_int(&r[16]),
            duration: as_int(&r[17]),
            position: real(&r[18]),
            played: as_int(&r[19]) != 0,
            download_path: as_text(&r[20]),
            download_state: as_text(&r[21]),
            download_progress: real(&r[22]),
            queue_pos: match &r[23] {
                Value::Int(n) => Some(*n),
                _ => None,
            },
            feed_title: as_text(&r[24]),
            feed_icon: as_text(&r[25]),
            feed_site: as_text(&r[26]),
        }
    }

    pub fn is_media(&self) -> bool {
        !self.enclosure_url.is_empty()
    }

    pub fn is_video(&self) -> bool {
        self.enclosure_type.starts_with("video/")
            || [".mp4", ".m4v", ".webm", ".mov"].iter().any(|e| self.enclosure_url.split('?').next().unwrap_or("").to_lowercase().ends_with(e))
    }

    /// The best HTML body: extracted page, full content, then summary.
    pub fn body_html(&self) -> &str {
        if !self.full_content.is_empty() {
            &self.full_content
        } else if self.content.len() > self.summary.len() {
            &self.content
        } else {
            &self.summary
        }
    }

    pub fn text(&self) -> String {
        html::to_text(self.body_html())
    }

    /// Short plain text for lists.
    pub fn excerpt(&self, max: usize) -> String {
        let src = if !self.summary.is_empty() { &self.summary } else { &self.content };
        let text = html::to_text(src);
        html::truncate(&text.split_whitespace().collect::<Vec<_>>().join(" "), max)
    }

    /// Where the episode plays from: the downloaded file when there is one
    /// (Lite: its path, opened by the system's player), the publisher's URL
    /// otherwise.
    pub fn play_url(&self) -> String {
        if self.download_state == "done" && !self.download_path.is_empty() {
            self.download_path.clone()
        } else {
            self.enclosure_url.clone()
        }
    }

    pub fn summary_json(&self) -> Json {
        let mut v = json!({
            "item_id": self.id,
            "feed_id": self.feed_id,
            "feed_title": self.feed_title,
            "feed_icon": self.feed_icon,
            "title": self.title,
            "url": self.url,
            "author": self.author,
            "excerpt": self.excerpt(220),
            "image": self.image_url,
            "published_at": self.published_at,
            "sort_at": self.sort_at,
            "read": self.read,
            "starred": self.starred,
        });
        if self.is_media() {
            v["media"] = json!({
                "url": self.enclosure_url,
                "type": self.enclosure_type,
                "length": self.enclosure_length,
                "video": self.is_video(),
                "play_url": self.play_url(),
                "duration": self.duration,
                "position": self.position,
                "played": self.played,
                "download_state": self.download_state,
                "download_progress": self.download_progress,
                "queue_pos": self.queue_pos,
            });
        }
        v
    }

    /// The article form: sanitized HTML for the window.
    pub fn full_json(&self, proxy_images: bool) -> Json {
        let mut v = self.summary_json();
        let base = if self.url.is_empty() { self.feed_site.as_str() } else { self.url.as_str() };
        v["content_html"] = json!(html::sanitize(
            self.body_html(),
            &html::SanitizeOptions { base: Some(base), image_proxy: proxy_images.then_some(IMAGE_PROXY) }
        ));
        v["has_full_text"] = json!(!self.full_content.is_empty());
        v["feed_site"] = json!(self.feed_site);
        v
    }
}

pub fn item(db: &Db, uid: &str, id: &str) -> Result<Item, AppError> {
    db.query(
        &format!("SELECT {ITEM_COLS} FROM feeds_items i JOIN feeds_feeds f ON f.id = i.feed_id WHERE i.id = ?1 AND i.user_id = ?2"),
        &[t(id), t(uid)],
    )?
    .first()
    .map(|r| Item::from_row(r))
    .ok_or_else(|| AppError::NotFound("item not found".into()))
}

#[derive(Debug, Clone, Default)]
pub struct ItemQuery {
    /// all | unread | starred | podcasts | queue | downloads | history
    pub view: String,
    pub feed_id: Option<String>,
    pub folder_id: Option<String>,
    pub q: Option<String>,
    pub limit: i64,
    pub offset: i64,
    /// Only items published/fetched after this ISO time.
    pub since: Option<String>,
    /// Oldest first.
    pub oldest_first: bool,
}

pub fn items(db: &Db, uid: &str, q: &ItemQuery) -> Result<Vec<Item>, AppError> {
    let mut filters = vec!["i.user_id = ?1".to_string()];
    let mut params = vec![t(uid)];
    let push = |params: &mut Vec<Value>, v: Value| -> usize {
        params.push(v);
        params.len()
    };
    let mut order = if q.oldest_first { "i.sort_at ASC".to_string() } else { "i.sort_at DESC".to_string() };
    match q.view.as_str() {
        "unread" => filters.push("i.read = 0".into()),
        "starred" => filters.push("i.starred = 1".into()),
        "podcasts" => filters.push("i.enclosure_url != ''".into()),
        "queue" => {
            filters.push("i.queue_pos IS NOT NULL".into());
            order = "i.queue_pos ASC".into();
        }
        "downloads" => filters.push("i.download_state != ''".into()),
        "history" => {
            filters.push("i.read_at IS NOT NULL".into());
            order = "i.read_at DESC".into();
        }
        _ => {}
    }
    if let Some(fid) = q.feed_id.as_deref().filter(|s| !s.is_empty()) {
        let n = push(&mut params, t(fid));
        filters.push(format!("i.feed_id = ?{n}"));
    }
    if let Some(fo) = q.folder_id.as_deref().filter(|s| !s.is_empty()) {
        let n = push(&mut params, t(fo));
        filters.push(format!("f.folder_id = ?{n}"));
    }
    if let Some(since) = q.since.as_deref().filter(|s| !s.is_empty()) {
        let n = push(&mut params, t(since));
        filters.push(format!("i.sort_at >= ?{n}"));
    }
    let limit = if q.limit <= 0 { 60 } else { q.limit.min(500) };
    let search = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(s) = search {
        if let (true, Some(m)) = (fts_enabled(db), fts_query(s)) {
            let mut p2 = params.clone();
            let n = push(&mut p2, t(m));
            let sql = format!(
                "SELECT {ITEM_COLS} FROM feeds_items_fts x JOIN feeds_items i ON i.id = x.item_id JOIN feeds_feeds f ON f.id = i.feed_id \
                 WHERE feeds_items_fts MATCH ?{n} AND x.user_id = ?1 AND {} ORDER BY bm25(feeds_items_fts, 0.0, 0.0, 6.0, 1.0), {order} \
                 LIMIT {limit} OFFSET {}",
                filters.join(" AND "),
                q.offset.max(0)
            );
            if let Ok(rows) = db.query(&sql, &p2) {
                return Ok(rows.iter().map(|r| Item::from_row(r)).collect());
            }
        }
        let n = push(&mut params, t(format!("%{}%", s.replace(['%', '_'], ""))));
        filters.push(format!("(i.title LIKE ?{n} OR i.summary LIKE ?{n} OR i.content LIKE ?{n})"));
    }
    let sql = format!(
        "SELECT {ITEM_COLS} FROM feeds_items i JOIN feeds_feeds f ON f.id = i.feed_id WHERE {} ORDER BY {order} LIMIT {limit} OFFSET {}",
        filters.join(" AND "),
        q.offset.max(0)
    );
    Ok(db.query(&sql, &params)?.iter().map(|r| Item::from_row(r)).collect())
}

#[derive(Debug, Default, Clone)]
pub struct Mark {
    pub read: Option<bool>,
    pub starred: Option<bool>,
    pub played: Option<bool>,
}

/// Set read / starred / played on some items. Returns how many changed.
pub fn mark(db: &Db, uid: &str, ids: &[String], m: &Mark) -> Result<usize, AppError> {
    let now = now_iso();
    let mut n = 0;
    begin(db);
    for id in ids {
        if let Some(r) = m.read {
            n += db.execute(
                "UPDATE feeds_items SET read = ?3, read_at = CASE WHEN ?3 = 1 THEN COALESCE(read_at, ?4) ELSE read_at END, notified = 1 \
                 WHERE id = ?1 AND user_id = ?2 AND read != ?3",
                &[t(id), t(uid), Value::Int(r as i64), t(&now)],
            )?;
        }
        if let Some(s) = m.starred {
            n += db.execute("UPDATE feeds_items SET starred = ?3 WHERE id = ?1 AND user_id = ?2 AND starred != ?3", &[t(id), t(uid), Value::Int(s as i64)])?;
        }
        if let Some(p) = m.played {
            n += db.execute(
                "UPDATE feeds_items SET played = ?3, played_at = CASE WHEN ?3 = 1 THEN ?4 ELSE NULL END, position = CASE WHEN ?3 = 1 THEN 0 ELSE position END, \
                 read = CASE WHEN ?3 = 1 THEN 1 ELSE read END, queue_pos = CASE WHEN ?3 = 1 THEN NULL ELSE queue_pos END WHERE id = ?1 AND user_id = ?2",
                &[t(id), t(uid), Value::Int(p as i64), t(&now)],
            )?;
        }
    }
    commit(db);
    Ok(n)
}

/// Mark everything in a scope read: all, one feed or one folder, optionally
/// only items older than `before`.
pub fn mark_all_read(db: &Db, uid: &str, feed_id: Option<&str>, folder_id: Option<&str>, before: Option<&str>) -> Result<usize, AppError> {
    let mut sql = "UPDATE feeds_items SET read = 1, read_at = ?2, notified = 1 WHERE user_id = ?1 AND read = 0".to_string();
    let mut params = vec![t(uid), t(now_iso())];
    if let Some(f) = feed_id.filter(|s| !s.is_empty()) {
        params.push(t(f));
        sql.push_str(&format!(" AND feed_id = ?{}", params.len()));
    }
    if let Some(fo) = folder_id.filter(|s| !s.is_empty()) {
        params.push(t(fo));
        sql.push_str(&format!(" AND feed_id IN (SELECT id FROM feeds_feeds WHERE folder_id = ?{})", params.len()));
    }
    if let Some(b) = before.filter(|s| !s.is_empty()) {
        params.push(t(b));
        sql.push_str(&format!(" AND sort_at <= ?{}", params.len()));
    }
    db.execute(&sql, &params)
}

/// Save the playback position; near the end counts as played.
pub fn set_position(db: &Db, uid: &str, id: &str, position: f64, duration: Option<f64>) -> Result<Item, AppError> {
    let it = item(db, uid, id)?;
    let dur = duration.filter(|d| *d > 0.0).unwrap_or(it.duration as f64);
    let position = position.max(0.0);
    let finished = dur > 0.0 && position >= dur - 30.0_f64.min(dur * 0.05);
    if finished {
        mark(db, uid, &[id.to_string()], &Mark { played: Some(true), ..Default::default() })?;
    } else {
        db.execute(
            "UPDATE feeds_items SET position = ?3, duration = CASE WHEN ?4 > 0 THEN ?4 ELSE duration END, read = 1, \
             read_at = COALESCE(read_at, ?5) WHERE id = ?1 AND user_id = ?2",
            &[t(id), t(uid), t(format!("{position}")), Value::Int(dur as i64), t(now_iso())],
        )?;
    }
    item(db, uid, id)
}

/* ── Queue ──────────────────────────────────────────────────── */

pub fn queue(db: &Db, uid: &str) -> Result<Vec<Item>, AppError> {
    items(db, uid, &ItemQuery { view: "queue".into(), limit: 500, ..Default::default() })
}

/// Queue operations: add (end), next (front), remove, clear, move (to index).
pub fn queue_op(db: &Db, uid: &str, op: &str, id: Option<&str>, index: Option<i64>) -> Result<Vec<Item>, AppError> {
    let mut ids: Vec<String> = queue(db, uid)?.into_iter().map(|i| i.id).collect();
    let need = || id.map(str::to_string).ok_or_else(|| AppError::BadRequest("item_id required".into()));
    match op {
        "add" | "next" | "move" => {
            let id = need()?;
            let it = item(db, uid, &id)?;
            if !it.is_media() {
                return Err(AppError::BadRequest("only episodes (items with audio or video) can be queued".into()));
            }
            ids.retain(|x| *x != id);
            let at = match op {
                "next" => 0,
                "move" => index.unwrap_or(ids.len() as i64).clamp(0, ids.len() as i64) as usize,
                _ => ids.len(),
            };
            ids.insert(at, id);
        }
        "remove" => {
            let id = need()?;
            ids.retain(|x| *x != id);
            db.execute("UPDATE feeds_items SET queue_pos = NULL WHERE id = ?1 AND user_id = ?2", &[t(&id), t(uid)])?;
        }
        "clear" => {
            db.execute("UPDATE feeds_items SET queue_pos = NULL WHERE user_id = ?1", &[t(uid)])?;
            ids.clear();
        }
        other => return Err(AppError::BadRequest(format!("unknown queue op '{other}' (add, next, remove, move, clear)"))),
    }
    begin(db);
    for (i, id) in ids.iter().enumerate() {
        let _ = db.execute("UPDATE feeds_items SET queue_pos = ?3 WHERE id = ?1 AND user_id = ?2", &[t(id), t(uid), Value::Int(i as i64)]);
    }
    commit(db);
    queue(db, uid)
}

/* ── Downloads ──────────────────────────────────────────────── */

pub fn set_download(db: &Db, id: &str, state: &str, progress: f64, path: Option<&str>) -> Result<(), AppError> {
    match path {
        Some(p) => db.execute(
            "UPDATE feeds_items SET download_state = ?2, download_progress = ?3, download_path = ?4 WHERE id = ?1",
            &[t(id), t(state), t(format!("{progress}")), t(p)],
        )?,
        None => db.execute("UPDATE feeds_items SET download_state = ?2, download_progress = ?3 WHERE id = ?1", &[t(id), t(state), t(format!("{progress}"))])?,
    };
    Ok(())
}

/// Downloads interrupted by a restart: (item id, user id, path).
pub fn unfinished_downloads(db: &Db) -> Result<Vec<(String, String, String)>, AppError> {
    Ok(db
        .query("SELECT id, user_id, download_path FROM feeds_items WHERE download_state IN ('queued', 'downloading')", &[])?
        .iter()
        .map(|r| (as_text(&r[0]), as_text(&r[1]), as_text(&r[2])))
        .collect())
}

/* ── Full text ──────────────────────────────────────────────── */

pub fn set_full_content(db: &Db, uid: &str, id: &str, html_body: &str) -> Result<(), AppError> {
    db.execute("UPDATE feeds_items SET full_content = ?3 WHERE id = ?1 AND user_id = ?2", &[t(id), t(uid), t(html_body)])?;
    if fts_enabled(db) {
        let it = item(db, uid, id)?;
        index_item(db, id, uid, &it.title, &item_text(&it.summary, &it.content, &it.full_content))?;
    }
    Ok(())
}

/// New items of a full-text feed still waiting for extraction.
pub fn needing_extraction(db: &Db, feed_id: &str, ids: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for id in ids {
        if let Ok(rows) = db.query(
            "SELECT i.id, i.url FROM feeds_items i WHERE i.id = ?1 AND i.feed_id = ?2 AND i.full_content = '' AND i.url != ''",
            &[t(id), t(feed_id)],
        ) {
            if let Some(r) = rows.first() {
                out.push((as_text(&r[0]), as_text(&r[1])));
            }
        }
    }
    out
}

/* ── Notifications ──────────────────────────────────────────── */

/// New items of feeds with notifications on that were not shown yet; they
/// are marked shown.
pub fn take_notifications(db: &Db, uid: &str) -> Result<Vec<Item>, AppError> {
    let list: Vec<Item> = db
        .query(
            &format!(
                "SELECT {ITEM_COLS} FROM feeds_items i JOIN feeds_feeds f ON f.id = i.feed_id \
                 WHERE i.user_id = ?1 AND i.notified = 0 AND i.read = 0 AND f.notify = 1 ORDER BY i.sort_at DESC LIMIT 20"
            ),
            &[t(uid)],
        )?
        .iter()
        .map(|r| Item::from_row(r))
        .collect();
    db.execute("UPDATE feeds_items SET notified = 1 WHERE user_id = ?1 AND notified = 0", &[t(uid)])?;
    Ok(list)
}

/// Accounts with new items to announce (feeds with notifications on, not
/// shown and not read), as `(user_id, marker)`: the marker changes when
/// another such item arrives, for the refresher's push.
pub fn pending_notifications(db: &Db) -> Result<Vec<(String, String)>, AppError> {
    Ok(db
        .query(
            "SELECT i.user_id, COUNT(*), MAX(i.id) FROM feeds_items i JOIN feeds_feeds f ON f.id = i.feed_id \
             WHERE i.notified = 0 AND i.read = 0 AND f.notify = 1 GROUP BY i.user_id",
            &[],
        )?
        .iter()
        .map(|r| {
            (
                lite_compat::util::as_text(&r[0]),
                format!("{}:{}", lite_compat::util::as_int(&r[1]), lite_compat::util::as_text(&r[2])),
            )
        })
        .collect())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::parse::{Enclosure, ParsedItem};

    pub fn test_db(fts: bool) -> (Db, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!("feeds-test-{}.db", uuid::Uuid::new_v4()));
        let db = Db::open(path.to_str().unwrap()).unwrap();
        let mut files = vec![include_str!("../migrations/001_init.sql")];
        if fts {
            files.push(include_str!("../migrations/002_fts.sql"));
        }
        for sql in files {
            let no_comments: String = sql.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
            for stmt in no_comments.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                db.execute(stmt, &[]).unwrap();
            }
        }
        (db, path)
    }

    fn item(guid: &str, title: &str, days_ago: i64) -> ParsedItem {
        ParsedItem {
            guid: guid.into(),
            url: format!("https://ex.com/{guid}"),
            title: title.into(),
            summary: format!("<p>About {title}</p>"),
            published: Some(Utc::now() - chrono::Duration::days(days_ago)),
            ..Default::default()
        }
    }

    fn sample() -> ParsedFeed {
        ParsedFeed {
            title: "Example".into(),
            site_url: "https://ex.com/".into(),
            items: vec![item("a", "Alpha rocket launch", 0), item("b", "Beta budget", 1), item("old", "Ancient", 90)],
            ..Default::default()
        }
    }

    #[test]
    fn subscribe_merge_and_counts() {
        let (db, path) = test_db(true);
        let f = insert_feed(&db, "u1", &NewFeed { url: "https://ex.com/rss", folder_id: None, title: None }, &sample(), "", "").unwrap();
        assert_eq!(f.kind, "news");
        let counts = feed_counts(&db, "u1").unwrap();
        // The 90-day-old item arrives read.
        assert_eq!(counts[&f.id], (2, 3));
        // A second fetch adds only the new item.
        let mut next = sample();
        next.items.insert(0, item("c", "Gamma", 0));
        let fresh = record_fetch(&db, &f, &next, "etag1", "").unwrap();
        assert_eq!(fresh.len(), 1);
        assert_eq!(feed(&db, "u1", &f.id).unwrap().etag, "etag1");
        // Other users see nothing.
        assert!(items(&db, "u2", &ItemQuery { view: "all".into(), ..Default::default() }).unwrap().is_empty());
        let unread = items(&db, "u1", &ItemQuery { view: "unread".into(), ..Default::default() }).unwrap();
        assert_eq!(unread.len(), 3);
        assert_eq!(unread[0].title, "Gamma");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn search_marks_and_mark_all() {
        let (db, path) = test_db(true);
        let f = insert_feed(&db, "u1", &NewFeed { url: "https://ex.com/rss", folder_id: None, title: None }, &sample(), "", "").unwrap();
        let hits = items(&db, "u1", &ItemQuery { q: Some("rock".into()), ..Default::default() }).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Alpha rocket launch");
        mark(&db, "u1", &[hits[0].id.clone()], &Mark { starred: Some(true), read: Some(true), ..Default::default() }).unwrap();
        let starred = items(&db, "u1", &ItemQuery { view: "starred".into(), ..Default::default() }).unwrap();
        assert_eq!(starred.len(), 1);
        assert!(starred[0].read);
        assert_eq!(mark_all_read(&db, "u1", Some(&f.id), None, None).unwrap(), 1);
        assert_eq!(view_counts(&db, "u1").unwrap()["unread"], 0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn search_without_fts_falls_back() {
        let (db, path) = test_db(false);
        insert_feed(&db, "u1", &NewFeed { url: "https://ex.com/rss", folder_id: None, title: None }, &sample(), "", "").unwrap();
        let hits = items(&db, "u1", &ItemQuery { q: Some("budget".into()), ..Default::default() }).unwrap();
        assert_eq!(hits.len(), 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn retention_keeps_starred_and_remembers_removed() {
        let (db, path) = test_db(true);
        let f = insert_feed(&db, "u1", &NewFeed { url: "https://ex.com/rss", folder_id: None, title: None }, &sample(), "", "").unwrap();
        // "old" is read and past 30 days: removed by prune (record_fetch prunes).
        let removed = prune(&db, "u1", Some(&f.id)).unwrap();
        assert_eq!(removed, 1);
        // It does not come back on the next fetch.
        let fresh = record_fetch(&db, &f, &sample(), "", "").unwrap();
        assert!(fresh.is_empty());
        assert_eq!(feed_counts(&db, "u1").unwrap()[&f.id].1, 2);
        // The item cap keeps starred items.
        save_settings(&db, "u1", &SettingsPatch { keep_items: Some(10), ..Default::default() }).unwrap();
        let mut many = sample();
        many.items = (0..15).map(|i| item(&format!("n{i}"), &format!("N{i}"), 0)).collect();
        record_fetch(&db, &f, &many, "", "").unwrap();
        assert!(feed_counts(&db, "u1").unwrap()[&f.id].1 <= 12);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn podcast_queue_and_position() {
        let (db, path) = test_db(true);
        let mut p = sample();
        for it in &mut p.items {
            it.enclosure = Some(Enclosure { url: format!("https://cdn.ex/{}.mp3", it.guid), mime: "audio/mpeg".into(), length: 1 });
            it.duration = 600;
        }
        let f = insert_feed(&db, "u1", &NewFeed { url: "https://ex.com/pod", folder_id: None, title: None }, &p, "", "").unwrap();
        assert_eq!(f.kind, "podcast");
        let eps = items(&db, "u1", &ItemQuery { view: "podcasts".into(), ..Default::default() }).unwrap();
        assert_eq!(eps.len(), 3);
        let (a, b) = (eps[0].id.clone(), eps[1].id.clone());
        queue_op(&db, "u1", "add", Some(&a), None).unwrap();
        let q = queue_op(&db, "u1", "next", Some(&b), None).unwrap();
        assert_eq!(q.iter().map(|i| i.id.clone()).collect::<Vec<_>>(), vec![b.clone(), a.clone()]);
        let it = set_position(&db, "u1", &a, 120.0, None).unwrap();
        assert_eq!(it.position, 120.0);
        assert!(!it.played);
        let it = set_position(&db, "u1", &a, 590.0, None).unwrap();
        assert!(it.played);
        assert_eq!(it.queue_pos, None, "a played episode leaves the queue");
        assert_eq!(queue(&db, "u1").unwrap().len(), 1);
        assert_eq!(view_counts(&db, "u1").unwrap()["queue"], 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn folders_and_feed_updates() {
        let (db, path) = test_db(true);
        let f = insert_feed(&db, "u1", &NewFeed { url: "https://ex.com/rss", folder_id: None, title: None }, &sample(), "", "").unwrap();
        let tech = folder_named(&db, "u1", "Tech").unwrap().unwrap();
        assert_eq!(folder_named(&db, "u1", "tech").unwrap().unwrap().id, tech.id);
        let f2 = update_feed(&db, "u1", &f.id, &FeedPatch { folder_id: Some(Some(tech.id.clone())), title: Some("Mine".into()), notify: Some(true), ..Default::default() }).unwrap();
        assert_eq!(f2.display_title(), "Mine");
        assert!(f2.notify);
        assert_eq!(resolve_feed(&db, "u1", "mine").unwrap().id, f.id);
        assert_eq!(resolve_feed(&db, "u1", "https://www.ex.com/").unwrap().id, f.id);
        let in_folder = items(&db, "u1", &ItemQuery { folder_id: Some(tech.id.clone()), ..Default::default() }).unwrap();
        assert_eq!(in_folder.len(), 3);
        delete_folder(&db, "u1", &tech.id).unwrap();
        assert_eq!(feed(&db, "u1", &f.id).unwrap().folder_id, None);
        delete_feed(&db, "u1", &f.id).unwrap();
        assert!(items(&db, "u1", &ItemQuery::default()).unwrap().is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn notifications_only_for_notify_feeds() {
        let (db, path) = test_db(true);
        let f = insert_feed(&db, "u1", &NewFeed { url: "https://ex.com/rss", folder_id: None, title: None }, &sample(), "", "").unwrap();
        let f = update_feed(&db, "u1", &f.id, &FeedPatch { notify: Some(true), ..Default::default() }).unwrap();
        let mut next = sample();
        next.items.insert(0, item("new", "Breaking", 0));
        record_fetch(&db, &f, &next, "", "").unwrap();
        let pending = pending_notifications(&db).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0, "u1");
        let n = take_notifications(&db, "u1").unwrap();
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].title, "Breaking");
        assert!(take_notifications(&db, "u1").unwrap().is_empty());
        assert!(pending_notifications(&db).unwrap().is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn backoff_doubles_and_caps() {
        assert_eq!(backoff_minutes(30, 1), 60);
        assert_eq!(backoff_minutes(30, 3), 240);
        assert_eq!(backoff_minutes(30, 20), 1440);
    }

    #[test]
    fn article_json_is_sanitized() {
        let (db, path) = test_db(true);
        let mut p = sample();
        p.items[0].content = "<p>Body<script>x()</script><img src=\"/a.png\"></p>".into();
        insert_feed(&db, "u1", &NewFeed { url: "https://ex.com/rss", folder_id: None, title: None }, &p, "", "").unwrap();
        let first = &items(&db, "u1", &ItemQuery { q: Some("alpha".into()), ..Default::default() }).unwrap()[0];
        let j = first.full_json(true);
        let html = j["content_html"].as_str().unwrap();
        assert!(!html.contains("script"));
        assert!(html.contains("/api/feeds/img?u=https%3A%2F%2Fex.com%2Fa.png"), "{html}");
        let _ = std::fs::remove_file(path);
    }
}
