//! The notes store: every read and write of the `notes`, `notes_attachments`
//! and `notes_fts` tables, shared by the REST routes and the agent tools so
//! the window and the assistant always see the same behaviour.
//!
//! All access goes through the SDK's synchronous [`Db`] (one connection on
//! the plugin's runtime thread). The FTS index is maintained here on every
//! write; when the SQLite build has no FTS5 (`notes_fts` missing) search
//! falls back to LIKE.

use base64::Engine as _;
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_opt_text, as_text};

use crate::text;

/// Note colours (the window maps each to a swatch). "" = no colour.
pub const COLORS: &[&str] = &["", "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink", "gray"];
/// Days a note stays in the trash before it is removed for good.
pub const TRASH_DAYS: i64 = 30;
/// Largest note body kept, in bytes.
pub const MAX_BODY: usize = 1024 * 1024;
/// Largest picture stored with a note.
pub const MAX_ATTACHMENT: usize = 20 * 1024 * 1024;
/// Where a stored picture is served; the body refers to it by this path.
pub const ATTACHMENT_PATH: &str = "/api/notes/files/";

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";
const COLS: &str = "id, title, body, tags, extra_tags, color, pinned, archived, trashed_at, created_at, updated_at";

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub extra_tags: Vec<String>,
    pub color: String,
    pub pinned: bool,
    pub archived: bool,
    pub trashed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl Note {
    fn from_row(r: &[Value]) -> Self {
        Note {
            id: as_text(&r[0]),
            title: as_text(&r[1]),
            body: as_text(&r[2]),
            tags: text::load_tags(&as_text(&r[3])),
            extra_tags: text::load_tags(&as_text(&r[4])),
            color: as_text(&r[5]),
            pinned: as_int(&r[6]) != 0,
            archived: as_int(&r[7]) != 0,
            trashed_at: as_opt_text(&r[8]).filter(|s| !s.is_empty()),
            created_at: as_text(&r[9]),
            updated_at: as_text(&r[10]),
        }
    }

    pub fn display_title(&self) -> String {
        text::display_title(&self.title, &self.body)
    }

    /// The list form: no body, a short excerpt instead.
    pub fn summary_json(&self) -> Json {
        let (done, total) = text::checklist_counts(&self.body);
        json!({
            "note_id": self.id,
            "title": self.title,
            "display_title": self.display_title(),
            "excerpt": text::excerpt(&self.title, &self.body, 160),
            "tags": self.tags,
            "color": self.color,
            "pinned": self.pinned,
            "archived": self.archived,
            "trashed": self.trashed_at.is_some(),
            "trashed_at": self.trashed_at,
            "checklist": { "done": done, "total": total },
            "has_images": self.body.contains(ATTACHMENT_PATH),
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }

    /// The full form: everything, with the body.
    pub fn full_json(&self) -> Json {
        let mut v = self.summary_json();
        v["body"] = json!(self.body);
        v["extra_tags"] = json!(self.extra_tags);
        v
    }
}

/* ── Index ──────────────────────────────────────────────────── */

/// Is the FTS5 index there (migration 002 applied)?
pub fn fts_enabled(db: &Db) -> bool {
    db.query("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'notes_fts'", &[])
        .map(|r| !r.is_empty())
        .unwrap_or(false)
}

fn index_note(db: &Db, uid: &str, n: &Note) -> Result<(), AppError> {
    if !fts_enabled(db) {
        return Ok(());
    }
    db.execute("DELETE FROM notes_fts WHERE note_id = ?1", &[Value::text(&n.id)])?;
    db.execute(
        "INSERT INTO notes_fts (note_id, user_id, title, body, tags) VALUES (?1, ?2, ?3, ?4, ?5)",
        &[
            Value::text(&n.id),
            Value::text(uid),
            Value::text(n.display_title()),
            Value::text(&n.body),
            Value::text(n.tags.join(" ")),
        ],
    )?;
    Ok(())
}

fn unindex(db: &Db, id: &str) -> Result<(), AppError> {
    if fts_enabled(db) {
        db.execute("DELETE FROM notes_fts WHERE note_id = ?1", &[Value::text(id)])?;
    }
    Ok(())
}

/// Rebuild the index when it does not hold exactly one row per note (notes
/// written before the index existed, or a crash between the two writes).
pub fn reindex_if_needed(db: &Db) -> Result<usize, AppError> {
    if !fts_enabled(db) {
        return Ok(0);
    }
    let notes = db.query("SELECT COUNT(*) FROM notes", &[])?;
    let indexed = db.query("SELECT COUNT(*) FROM notes_fts", &[])?;
    let missing = db.query(
        "SELECT COUNT(*) FROM notes WHERE id NOT IN (SELECT note_id FROM notes_fts)",
        &[],
    )?;
    let count = |r: &Vec<Vec<Value>>| r.first().map(|row| as_int(&row[0])).unwrap_or(0);
    if count(&notes) == count(&indexed) && count(&missing) == 0 {
        return Ok(0);
    }
    db.execute("DELETE FROM notes_fts", &[])?;
    let rows = db.query(&format!("SELECT user_id, {COLS} FROM notes"), &[])?;
    for r in &rows {
        let uid = as_text(&r[0]);
        index_note(db, &uid, &Note::from_row(&r[1..]))?;
    }
    Ok(rows.len())
}

/* ── Reads ──────────────────────────────────────────────────── */

pub fn get(db: &Db, uid: &str, id: &str) -> Result<Option<Note>, AppError> {
    let rows = db.query(
        &format!("SELECT {COLS} FROM notes WHERE id = ?1 AND user_id = ?2"),
        &[Value::text(id), Value::text(uid)],
    )?;
    Ok(rows.first().map(|r| Note::from_row(r)))
}

/// A note named by the caller: its id, or its title (case-insensitive;
/// a note outside the trash and the most recently changed one wins).
pub fn resolve(db: &Db, uid: &str, id_or_title: &str) -> Result<Note, AppError> {
    let key = id_or_title.trim();
    if key.is_empty() {
        return Err(AppError::BadRequest("note_id required".into()));
    }
    if let Some(n) = get(db, uid, key)? {
        return Ok(n);
    }
    let all = db.query(
        &format!(
            "SELECT {COLS} FROM notes WHERE user_id = ?1 \
             ORDER BY (trashed_at IS NOT NULL) ASC, updated_at DESC"
        ),
        &[Value::text(uid)],
    )?;
    let lower = key.to_lowercase();
    let notes: Vec<Note> = all.iter().map(|r| Note::from_row(r)).collect();
    notes
        .iter()
        .find(|n| n.display_title().to_lowercase() == lower)
        .or_else(|| notes.iter().find(|n| n.id.starts_with(key) && key.len() >= 6))
        .cloned()
        .ok_or_else(|| AppError::NotFound(format!("note not found: {key}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Active notes (not archived, not in the trash).
    Notes,
    /// Pinned active notes.
    Pinned,
    Archive,
    Trash,
    /// Active and archived notes.
    All,
}

impl View {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|s| s.trim().to_lowercase()).as_deref() {
            Some("archive") | Some("archived") => View::Archive,
            Some("trash") | Some("trashed") | Some("deleted") => View::Trash,
            Some("pinned") => View::Pinned,
            Some("all") | Some("everything") => View::All,
            _ => View::Notes,
        }
    }

    fn sql(self) -> &'static str {
        match self {
            View::Notes => "n.trashed_at IS NULL AND n.archived = 0",
            View::Pinned => "n.trashed_at IS NULL AND n.archived = 0 AND n.pinned = 1",
            View::Archive => "n.trashed_at IS NULL AND n.archived = 1",
            View::Trash => "n.trashed_at IS NOT NULL",
            View::All => "n.trashed_at IS NULL",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            View::Notes => "notes",
            View::Pinned => "pinned",
            View::Archive => "archive",
            View::Trash => "trash",
            View::All => "all",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ListQuery {
    pub view: Option<String>,
    pub tag: Option<String>,
    pub q: Option<String>,
    pub limit: Option<i64>,
}

/// One list row: the note and, while searching, the matching excerpt with
/// the hits between `\u{2}` and `\u{3}`.
pub struct Hit {
    pub note: Note,
    pub snippet: Option<String>,
}

pub fn list(db: &Db, uid: &str, q: &ListQuery) -> Result<Vec<Hit>, AppError> {
    let view = View::parse(q.view.as_deref());
    let limit = q.limit.unwrap_or(500).clamp(1, 2000);
    let (words, mut tags) = text::search_terms(q.q.as_deref().unwrap_or(""));
    if let Some(t) = q.tag.as_deref().and_then(text::clean_tag) {
        tags.push(t);
    }
    let mut filters = vec![view.sql().to_string(), "n.user_id = ?1".to_string()];
    let mut params = vec![Value::text(uid)];
    for t in &tags {
        params.push(Value::text(format!("% {t} %")));
        filters.push(format!("n.tags LIKE ?{}", params.len()));
    }
    let order = if view == View::Trash {
        "n.trashed_at DESC, n.rowid DESC"
    } else {
        "n.pinned DESC, n.updated_at DESC, n.rowid DESC"
    };
    let cols = COLS.split(", ").map(|c| format!("n.{c}")).collect::<Vec<_>>().join(", ");

    if let Some(expr) = text::fts_query(&words).filter(|_| fts_enabled(db)) {
        params.push(Value::text(expr));
        let m = params.len();
        params.push(Value::Int(limit));
        let sql = format!(
            "SELECT {cols}, snippet(notes_fts, 3, char(2), char(3), '…', 16) \
             FROM notes_fts f JOIN notes n ON n.id = f.note_id \
             WHERE notes_fts MATCH ?{m} AND {} \
             ORDER BY bm25(notes_fts, 0.0, 0.0, 8.0, 1.0, 4.0), n.updated_at DESC LIMIT ?{}",
            filters.join(" AND "),
            params.len()
        );
        match db.query(&sql, &params) {
            Ok(rows) => {
                return Ok(rows
                    .iter()
                    .map(|r| Hit { note: Note::from_row(&r[..11]), snippet: as_opt_text(&r[11]) })
                    .collect())
            }
            // A query FTS5 cannot parse despite the quoting: fall through to LIKE.
            Err(_) => {
                params.truncate(m - 1);
            }
        }
    }

    for w in &words {
        let pat = format!("%{}%", w.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        params.push(Value::text(pat));
        let i = params.len();
        filters.push(format!("(n.title LIKE ?{i} ESCAPE '\\' OR n.body LIKE ?{i} ESCAPE '\\')"));
    }
    params.push(Value::Int(limit));
    let sql = format!(
        "SELECT {cols} FROM notes n WHERE {} ORDER BY {order} LIMIT ?{}",
        filters.join(" AND "),
        params.len()
    );
    let rows = db.query(&sql, &params)?;
    Ok(rows
        .iter()
        .map(|r| {
            let note = Note::from_row(r);
            let snippet = (!words.is_empty()).then(|| text::snippet_around(&note.body, &words, 160));
            Hit { note, snippet }
        })
        .collect())
}

/// Tags of the notes outside the trash with how many notes carry each.
pub fn tag_counts(db: &Db, uid: &str) -> Result<Vec<(String, i64)>, AppError> {
    let rows = db.query(
        "SELECT tags FROM notes WHERE user_id = ?1 AND trashed_at IS NULL AND tags != ''",
        &[Value::text(uid)],
    )?;
    let mut counts: std::collections::BTreeMap<String, i64> = Default::default();
    for r in &rows {
        for t in text::load_tags(&as_text(&r[0])) {
            *counts.entry(t).or_default() += 1;
        }
    }
    Ok(counts.into_iter().collect())
}

/// How many notes each view holds (for the window's counts).
pub fn view_counts(db: &Db, uid: &str) -> Result<Json, AppError> {
    let rows = db.query(
        "SELECT \
           SUM(trashed_at IS NULL AND archived = 0), \
           SUM(trashed_at IS NULL AND archived = 1), \
           SUM(trashed_at IS NOT NULL) \
         FROM notes WHERE user_id = ?1",
        &[Value::text(uid)],
    )?;
    let r = rows.first();
    let n = |i: usize| r.map(|r| as_int(&r[i])).unwrap_or(0);
    Ok(json!({ "notes": n(0), "archive": n(1), "trash": n(2) }))
}

/* ── Writes ─────────────────────────────────────────────────── */

pub fn clean_color(c: &str) -> Result<String, AppError> {
    let c = c.trim().to_lowercase();
    let c = if c == "none" || c == "default" { String::new() } else { c };
    if COLORS.contains(&c.as_str()) {
        Ok(c)
    } else {
        Err(AppError::BadRequest(format!("unknown colour '{c}' (use one of: {})", COLORS[1..].join(", "))))
    }
}

fn clean_body(b: &str) -> Result<String, AppError> {
    let b = b.replace("\r\n", "\n");
    if b.len() > MAX_BODY {
        return Err(AppError::BadRequest("the note is too long (1 MB max)".into()));
    }
    Ok(b)
}

fn clean_title(t: &str) -> String {
    t.trim().replace('\n', " ").chars().take(200).collect()
}

#[derive(Debug, Clone, Default)]
pub struct NewNote {
    pub title: String,
    pub body: String,
    pub extra_tags: Vec<String>,
    pub color: String,
    pub pinned: bool,
}

pub fn create(db: &Db, uid: &str, new: NewNote) -> Result<Note, AppError> {
    let id = uuid::Uuid::new_v4().to_string();
    let title = clean_title(&new.title);
    let body = clean_body(&new.body)?;
    let color = clean_color(&new.color)?;
    let extra: Vec<String> = new.extra_tags.iter().filter_map(|t| text::clean_tag(t)).collect();
    let tags = text::all_tags(&body, &extra);
    db.execute(
        &format!(
            "INSERT INTO notes (id, user_id, title, body, tags, extra_tags, color, pinned, archived, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, {NOW}, {NOW})"
        ),
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(&title),
            Value::text(&body),
            Value::text(text::store_tags(&tags)),
            Value::text(text::store_tags(&extra)),
            Value::text(&color),
            Value::Int(i64::from(new.pinned)),
        ],
    )?;
    let note = get(db, uid, &id)?.ok_or_else(|| AppError::Internal("note vanished".into()))?;
    index_note(db, uid, &note)?;
    crate::search::changed(uid, &note);
    Ok(note)
}

/// Writes a note as another copy has it, with its id and its times ([`crate::sync`]).
pub(crate) fn put(db: &Db, uid: &str, n: &Note) -> Result<(), AppError> {
    let (title, body) = (clean_title(&n.title), clean_body(&n.body)?);
    let color = clean_color(&n.color).unwrap_or_default();
    let extra: Vec<String> = n.extra_tags.iter().filter_map(|t| text::clean_tag(t)).collect();
    let tags = text::all_tags(&body, &extra);
    db.execute(
        "INSERT INTO notes (id, user_id, title, body, tags, extra_tags, color, pinned, archived, trashed_at, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) \
         ON CONFLICT (id) DO UPDATE SET title = ?3, body = ?4, tags = ?5, extra_tags = ?6, color = ?7, pinned = ?8, archived = ?9, \
         trashed_at = ?10, created_at = ?11, updated_at = ?12 WHERE user_id = ?2",
        &[
            Value::text(&n.id),
            Value::text(uid),
            Value::text(title),
            Value::text(body),
            Value::text(text::store_tags(&tags)),
            Value::text(text::store_tags(&extra)),
            Value::text(color),
            Value::Int(i64::from(n.pinned)),
            Value::Int(i64::from(n.archived)),
            n.trashed_at.as_ref().map_or(Value::Null, Value::text),
            Value::text(&n.created_at),
            Value::text(&n.updated_at),
        ],
    )?;
    if let Some(note) = get(db, uid, &n.id)? {
        index_note(db, uid, &note)?;
        crate::search::changed(uid, &note);
    }
    Ok(())
}

/// A partial change; `None` keeps the field.
#[derive(Debug, Clone, Default)]
pub struct Patch {
    pub title: Option<String>,
    pub body: Option<String>,
    pub extra_tags: Option<Vec<String>>,
    pub color: Option<String>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
}

pub fn update(db: &Db, uid: &str, id: &str, p: Patch) -> Result<Note, AppError> {
    let cur = get(db, uid, id)?.ok_or_else(|| AppError::NotFound("note not found".into()))?;
    let title = p.title.as_deref().map(clean_title).unwrap_or_else(|| cur.title.clone());
    let body = match p.body.as_deref() {
        Some(b) => clean_body(b)?,
        None => cur.body.clone(),
    };
    let extra: Vec<String> = p
        .extra_tags
        .map(|v| v.iter().filter_map(|t| text::clean_tag(t)).collect())
        .unwrap_or_else(|| cur.extra_tags.clone());
    let color = match p.color.as_deref() {
        Some(c) => clean_color(c)?,
        None => cur.color.clone(),
    };
    let pinned = p.pinned.unwrap_or(cur.pinned);
    let archived = p.archived.unwrap_or(cur.archived);
    let tags = text::all_tags(&body, &extra);
    // "Modified" means the content changed; pinning or archiving does not
    // move a note in the list.
    let touched = title != cur.title || body != cur.body || tags != cur.tags || color != cur.color;
    let stamp = if touched { NOW } else { "updated_at" };
    db.execute(
        &format!(
            "UPDATE notes SET title = ?1, body = ?2, tags = ?3, extra_tags = ?4, color = ?5, \
             pinned = ?6, archived = ?7, updated_at = {stamp} WHERE id = ?8 AND user_id = ?9"
        ),
        &[
            Value::text(&title),
            Value::text(&body),
            Value::text(text::store_tags(&tags)),
            Value::text(text::store_tags(&extra)),
            Value::text(&color),
            Value::Int(i64::from(pinned)),
            Value::Int(i64::from(archived)),
            Value::text(id),
            Value::text(uid),
        ],
    )?;
    let note = get(db, uid, id)?.ok_or_else(|| AppError::NotFound("note not found".into()))?;
    if touched {
        index_note(db, uid, &note)?;
        crate::search::changed(uid, &note);
    }
    Ok(note)
}

/// Add and remove tags. A removed tag written as `#tag` in the body is
/// turned into the plain word there.
pub fn retag(db: &Db, uid: &str, id: &str, add: &[String], remove: &[String]) -> Result<Note, AppError> {
    let cur = get(db, uid, id)?.ok_or_else(|| AppError::NotFound("note not found".into()))?;
    let mut extra = cur.extra_tags.clone();
    let mut body = cur.body.clone();
    for t in remove.iter().filter_map(|t| text::clean_tag(t)) {
        extra.retain(|e| *e != t);
        body = text::unhash_tag(&body, &t);
    }
    let in_body = text::parse_hashtags(&body);
    for t in add.iter().filter_map(|t| text::clean_tag(t)) {
        if !extra.contains(&t) && !in_body.contains(&t) {
            extra.push(t);
        }
    }
    update(db, uid, id, Patch { body: Some(body), extra_tags: Some(extra), ..Default::default() })
}

pub fn trash(db: &Db, uid: &str, id: &str) -> Result<Note, AppError> {
    db.execute(
        &format!("UPDATE notes SET trashed_at = {NOW} WHERE id = ?1 AND user_id = ?2 AND trashed_at IS NULL"),
        &[Value::text(id), Value::text(uid)],
    )?;
    let note = get(db, uid, id)?.ok_or_else(|| AppError::NotFound("note not found".into()))?;
    crate::search::changed(uid, &note);
    Ok(note)
}

pub fn restore(db: &Db, uid: &str, id: &str) -> Result<Note, AppError> {
    db.execute(
        "UPDATE notes SET trashed_at = NULL WHERE id = ?1 AND user_id = ?2",
        &[Value::text(id), Value::text(uid)],
    )?;
    let note = get(db, uid, id)?.ok_or_else(|| AppError::NotFound("note not found".into()))?;
    crate::search::changed(uid, &note);
    Ok(note)
}

/// Remove a note for good, with its pictures and its index row.
pub fn purge(db: &Db, uid: &str, id: &str) -> Result<bool, AppError> {
    let n = db.execute("DELETE FROM notes WHERE id = ?1 AND user_id = ?2", &[Value::text(id), Value::text(uid)])?;
    if n > 0 {
        db.execute("DELETE FROM notes_attachments WHERE note_id = ?1", &[Value::text(id)])?;
        unindex(db, id)?;
        crate::search::gone(uid, vec![id.to_string()]);
    }
    Ok(n > 0)
}

pub fn empty_trash(db: &Db, uid: &str) -> Result<usize, AppError> {
    let rows = db.query(
        "SELECT id FROM notes WHERE user_id = ?1 AND trashed_at IS NOT NULL",
        &[Value::text(uid)],
    )?;
    let mut n = 0;
    for r in &rows {
        if purge(db, uid, &as_text(&r[0]))? {
            n += 1;
        }
    }
    Ok(n)
}

/// Remove the notes that have been in the trash longer than [`TRASH_DAYS`].
pub fn purge_expired(db: &Db) -> Result<usize, AppError> {
    let rows = db.query(
        &format!(
            "SELECT id, user_id FROM notes WHERE trashed_at IS NOT NULL \
             AND trashed_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-{TRASH_DAYS} days')"
        ),
        &[],
    )?;
    let mut n = 0;
    for r in &rows {
        if purge(db, &as_text(&r[1]), &as_text(&r[0]))? {
            n += 1;
        }
    }
    Ok(n)
}

/* ── Pictures ───────────────────────────────────────────────── */

/// The picture types a note keeps (what the window can show).
pub fn image_mime(mime: &str, name: &str) -> Option<&'static str> {
    let m = mime.split(';').next().unwrap_or("").trim().to_lowercase();
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    match (m.as_str(), ext.as_str()) {
        ("image/png", _) | (_, "png") => Some("image/png"),
        ("image/jpeg", _) | ("image/jpg", _) | (_, "jpg") | (_, "jpeg") => Some("image/jpeg"),
        ("image/gif", _) | (_, "gif") => Some("image/gif"),
        ("image/webp", _) | (_, "webp") => Some("image/webp"),
        ("image/bmp", _) | (_, "bmp") => Some("image/bmp"),
        ("image/avif", _) | (_, "avif") => Some("image/avif"),
        _ => None,
    }
}

pub fn add_attachment(db: &Db, uid: &str, note_id: &str, name: &str, mime: &str, bytes: Vec<u8>) -> Result<Json, AppError> {
    get(db, uid, note_id)?.ok_or_else(|| AppError::NotFound("note not found".into()))?;
    if bytes.is_empty() {
        return Err(AppError::BadRequest("empty file".into()));
    }
    if bytes.len() > MAX_ATTACHMENT {
        return Err(AppError::BadRequest("the picture is too large (20 MB max)".into()));
    }
    let mime = image_mime(mime, name).ok_or_else(|| AppError::BadRequest("only pictures can be added to a note".into()))?;
    let id = uuid::Uuid::new_v4().to_string();
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(120).collect();
    let size = bytes.len() as i64;
    db.execute(
        &format!(
            "INSERT INTO notes_attachments (id, user_id, note_id, name, mime, size, data, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, {NOW})"
        ),
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(note_id),
            Value::text(&name),
            Value::text(mime),
            Value::Int(size),
            Value::blob(bytes),
        ],
    )?;
    Ok(json!({
        "attachment_id": id,
        "url": format!("{ATTACHMENT_PATH}{id}"),
        "name": name,
        "mime": mime,
        "size": size,
    }))
}

/// Keeps a picture another copy has, under the same id. One of a note that is not here is
/// left out.
pub(crate) fn put_attachment(db: &Db, uid: &str, id: &str, note_id: &str, name: &str, mime: &str, bytes: Vec<u8>) -> Result<(), AppError> {
    let Some(mime) = image_mime(mime, name) else { return Ok(()) };
    let name: String = name.chars().filter(|c| !c.is_control()).take(120).collect();
    db.execute(
        &format!(
            "INSERT OR IGNORE INTO notes_attachments (id, user_id, note_id, name, mime, size, data, created_at) \
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, {NOW} WHERE EXISTS (SELECT 1 FROM notes WHERE id = ?3 AND user_id = ?2)"
        ),
        &[Value::text(id), Value::text(uid), Value::text(note_id), Value::text(name), Value::text(mime), Value::Int(bytes.len() as i64), Value::blob(bytes)],
    )?;
    Ok(())
}

/// (mime, name, bytes) of a stored picture.
pub fn get_attachment(db: &Db, uid: &str, id: &str) -> Result<(String, String, Vec<u8>), AppError> {
    let rows = db.query(
        "SELECT mime, name, data FROM notes_attachments WHERE id = ?1 AND user_id = ?2",
        &[Value::text(id), Value::text(uid)],
    )?;
    let r = rows.first().ok_or_else(|| AppError::NotFound("picture not found".into()))?;
    let data = match &r[2] {
        Value::Blob(b) => b.clone(),
        Value::Text(t) => t.as_bytes().to_vec(),
        _ => Vec::new(),
    };
    Ok((as_text(&r[0]), as_text(&r[1]), data))
}

/* ── Markdown files ─────────────────────────────────────────── */

/// The note as a self-contained Markdown file: the title as a heading, the
/// body, tags set outside the body as a closing `#tag` line, and the stored
/// pictures inlined as `data:` URLs so the file opens anywhere.
pub fn export_markdown(db: &Db, uid: &str, note: &Note) -> Result<String, AppError> {
    let mut out = String::new();
    let title = note.title.trim();
    let first = note.body.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    if !title.is_empty() && first.trim_start_matches('#').trim() != title {
        out.push_str(&format!("# {title}\n\n"));
    }
    let mut body = note.body.clone();
    let mut search_from = 0;
    while let Some(pos) = body[search_from..].find(ATTACHMENT_PATH) {
        let start = search_from + pos;
        let id_start = start + ATTACHMENT_PATH.len();
        let id_end = body[id_start..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .map(|i| id_start + i)
            .unwrap_or(body.len());
        let id = body[id_start..id_end].to_string();
        match get_attachment(db, uid, &id) {
            Ok((mime, _, bytes)) => {
                let data = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes));
                body.replace_range(start..id_end, &data);
                search_from = start + data.len();
            }
            Err(_) => search_from = id_end,
        }
    }
    out.push_str(body.trim_end());
    let in_body = text::parse_hashtags(&note.body);
    let extra: Vec<String> = note.extra_tags.iter().filter(|t| !in_body.contains(t)).map(|t| format!("#{t}")).collect();
    if !extra.is_empty() {
        out.push_str("\n\n");
        out.push_str(&extra.join(" "));
    }
    out.push('\n');
    Ok(out)
}

/// A file name for the exported note.
pub fn export_name(note: &Note) -> String {
    let title = note.display_title();
    lite_compat::util::filename_for_title(&title, "md", "note")
}

/// Create a note from an imported `.md` / `.txt` file.
pub fn import_text(db: &Db, uid: &str, name: &str, content: &str) -> Result<Note, AppError> {
    let lower = name.to_lowercase();
    if !(lower.ends_with(".md") || lower.ends_with(".markdown") || lower.ends_with(".txt") || lower.ends_with(".text") || !lower.contains('.')) {
        return Err(AppError::BadRequest("only .md and .txt files can be imported".into()));
    }
    let (title, body) = text::split_import(name, content);
    create(db, uid, NewNote { title, body, ..Default::default() })
}

/* ── The user's home (export/import from the assistant) ─────── */

/// The home a tool or route works in: the caller's real OS home when the
/// account is bound to one, else the virtual `~/.shiny/home/<id>` the Files
/// plugin serves.
pub fn home_for(user_id: &str, os_home: Option<&str>) -> std::path::PathBuf {
    match os_home.map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => std::path::PathBuf::from(h),
        None => {
            let base = std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));
            base.join(".shiny").join("home").join(lite_compat::util::sanitize_user(user_id))
        }
    }
}

fn inside_home(rel: &str) -> Result<String, AppError> {
    let rel = rel.trim().trim_start_matches("~/").trim_matches('/').to_string();
    let p = std::path::Path::new(&rel);
    if p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(AppError::BadRequest("the path must be inside the home folder".into()));
    }
    Ok(rel)
}

/// Write `bytes` as `name` into `dir` (home-relative, created when missing)
/// without overwriting: "Note (1).md". Returns the home-relative path.
pub fn save_into_home(home: &std::path::Path, dir: &str, name: &str, bytes: &[u8]) -> Result<String, AppError> {
    let dir = inside_home(dir)?;
    let target = if dir.is_empty() { home.to_path_buf() } else { home.join(&dir) };
    std::fs::create_dir_all(&target).map_err(|e| AppError::BadRequest(format!("could not create {dir}: {e}")))?;
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    let mut candidate = target.join(name);
    let mut n = 1;
    while candidate.exists() {
        candidate = target.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    std::fs::write(&candidate, bytes).map_err(|e| AppError::BadRequest(format!("could not write the file: {e}")))?;
    Ok(candidate.strip_prefix(home).unwrap_or(&candidate).to_string_lossy().into_owned())
}

/// Read a home-relative text file (for import), at most 2 MB.
pub fn read_from_home(home: &std::path::Path, rel: &str) -> Result<(String, String), AppError> {
    let rel = inside_home(rel)?;
    if rel.is_empty() {
        return Err(AppError::BadRequest("path required".into()));
    }
    let path = home.join(&rel);
    let meta = std::fs::metadata(&path).map_err(|_| AppError::NotFound(format!("file not found: {rel}")))?;
    if !meta.is_file() {
        return Err(AppError::BadRequest(format!("not a file: {rel}")));
    }
    if meta.len() > 2 * 1024 * 1024 {
        return Err(AppError::BadRequest("the file is too large to import (2 MB max)".into()));
    }
    let bytes = std::fs::read(&path).map_err(|e| AppError::BadRequest(format!("could not read {rel}: {e}")))?;
    let text = String::from_utf8(bytes).map_err(|_| AppError::BadRequest("the file is not UTF-8 text".into()))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| rel.clone());
    Ok((name, text))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A fresh database with the plugin's migrations applied.
    pub fn test_db(fts: bool) -> (Db, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!("notes-test-{}.db", uuid::Uuid::new_v4()));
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

    fn new(title: &str, body: &str) -> NewNote {
        NewNote { title: title.into(), body: body.into(), ..Default::default() }
    }

    #[test]
    fn create_update_and_order() {
        let (db, path) = test_db(true);
        let a = create(&db, "u1", new("", "# Shopping\n- [ ] milk #home")).unwrap();
        let b = create(&db, "u1", new("Work plan", "ship #work")).unwrap();
        create(&db, "u2", new("Other user", "secret")).unwrap();
        assert_eq!(a.tags, vec!["home"]);
        assert_eq!(a.display_title(), "Shopping");

        // Newest first, pinned before everything.
        let ids: Vec<String> = list(&db, "u1", &ListQuery::default()).unwrap().into_iter().map(|h| h.note.id).collect();
        assert_eq!(ids, vec![b.id.clone(), a.id.clone()]);
        update(&db, "u1", &a.id, Patch { pinned: Some(true), ..Default::default() }).unwrap();
        let ids: Vec<String> = list(&db, "u1", &ListQuery::default()).unwrap().into_iter().map(|h| h.note.id).collect();
        assert_eq!(ids, vec![a.id.clone(), b.id.clone()]);

        // Pinning does not count as a modification.
        let pinned = get(&db, "u1", &a.id).unwrap().unwrap();
        assert_eq!(pinned.updated_at, a.updated_at);

        // Another user's notes stay invisible.
        assert!(get(&db, "u2", &a.id).unwrap().is_none());
        assert!(resolve(&db, "u1", "other user").is_err());
        assert_eq!(resolve(&db, "u1", "WORK PLAN").unwrap().id, b.id);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn search_with_and_without_fts() {
        for fts in [true, false] {
            let (db, path) = test_db(fts);
            assert_eq!(fts_enabled(&db), fts);
            let a = create(&db, "u", new("Ricetta", "Pasta al pomodoro e basilico #cucina")).unwrap();
            create(&db, "u", new("Viaggio", "Città di Roma, treno alle 9")).unwrap();
            let q = |s: &str| list(&db, "u", &ListQuery { q: Some(s.into()), ..Default::default() }).unwrap();
            let hits = q("pomod");
            assert_eq!(hits.len(), 1, "fts={fts}");
            assert_eq!(hits[0].note.id, a.id);
            assert!(hits[0].snippet.as_deref().unwrap_or("").contains("omodoro"));
            assert_eq!(q("#cucina").len(), 1);
            assert_eq!(q("\"NEAR(\" OR").len(), 0);
            if fts {
                // Diacritics folded by the index.
                assert_eq!(q("citta").len(), 1);
            }
            // The index follows edits.
            update(&db, "u", &a.id, Patch { body: Some("Risotto".into()), ..Default::default() }).unwrap();
            assert_eq!(q("pomodoro").len(), 0);
            assert_eq!(q("risotto").len(), 1);
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn tags_filter_and_retag() {
        let (db, path) = test_db(true);
        let a = create(&db, "u", new("A", "about #work and #ideas")).unwrap();
        create(&db, "u", new("B", "#ideas only")).unwrap();
        let by_tag = |t: &str| list(&db, "u", &ListQuery { tag: Some(t.into()), ..Default::default() }).unwrap().len();
        assert_eq!(by_tag("ideas"), 2);
        assert_eq!(by_tag("#WORK"), 1);
        let n = retag(&db, "u", &a.id, &["Urgent".into()], &["work".into()]).unwrap();
        assert_eq!(n.tags, vec!["ideas", "urgent"]);
        assert_eq!(n.body, "about work and #ideas");
        assert_eq!(tag_counts(&db, "u").unwrap(), vec![("ideas".into(), 2), ("urgent".into(), 1)]);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn trash_restore_purge() {
        let (db, path) = test_db(true);
        let a = create(&db, "u", new("A", "x")).unwrap();
        create(&db, "u", new("B", "y")).unwrap();
        let t = trash(&db, "u", &a.id).unwrap();
        assert!(t.trashed_at.is_some());
        let v = |name: &str| list(&db, "u", &ListQuery { view: Some(name.into()), ..Default::default() }).unwrap().len();
        assert_eq!((v("notes"), v("trash")), (1, 1));
        restore(&db, "u", &a.id).unwrap();
        assert_eq!((v("notes"), v("trash")), (2, 0));
        update(&db, "u", &a.id, Patch { archived: Some(true), ..Default::default() }).unwrap();
        assert_eq!((v("notes"), v("archive"), v("all")), (1, 1, 2));
        trash(&db, "u", &a.id).unwrap();
        add_attachment(&db, "u", &a.id, "p.png", "image/png", vec![1, 2, 3]).unwrap();
        // Old trash is purged.
        db.execute("UPDATE notes SET trashed_at = '2000-01-01T00:00:00.000Z' WHERE id = ?1", &[Value::text(&a.id)]).unwrap();
        assert_eq!(purge_expired(&db).unwrap(), 1);
        assert!(get(&db, "u", &a.id).unwrap().is_none());
        let left = db.query("SELECT COUNT(*) FROM notes_attachments", &[]).unwrap();
        assert_eq!(as_int(&left[0][0]), 0);
        assert_eq!(view_counts(&db, "u").unwrap(), json!({ "notes": 1, "archive": 0, "trash": 0 }));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn attachments_and_export() {
        let (db, path) = test_db(true);
        let a = create(&db, "u", new("Trip", "")).unwrap();
        let att = add_attachment(&db, "u", &a.id, "shot.png", "image/png", b"PNGDATA".to_vec()).unwrap();
        assert!(add_attachment(&db, "u", &a.id, "x.exe", "application/x-msdownload", vec![1]).is_err());
        let url = att["url"].as_str().unwrap().to_string();
        let body = format!("Day one\n\n![shot]({url})\n#travel");
        let n = update(&db, "u", &a.id, Patch { body: Some(body), extra_tags: Some(vec!["summer".into()]), ..Default::default() }).unwrap();
        assert!(n.summary_json()["has_images"].as_bool().unwrap());
        let (mime, _, bytes) = get_attachment(&db, "u", att["attachment_id"].as_str().unwrap()).unwrap();
        assert_eq!((mime.as_str(), bytes.as_slice()), ("image/png", b"PNGDATA".as_slice()));
        assert!(get_attachment(&db, "other", att["attachment_id"].as_str().unwrap()).is_err());
        let md = export_markdown(&db, "u", &n).unwrap();
        assert!(md.starts_with("# Trip\n\nDay one"));
        assert!(md.contains("data:image/png;base64,UE5HREFUQQ=="));
        assert!(md.trim_end().ends_with("#summer"));
        assert_eq!(export_name(&n), "Trip.md");

        // Round trip through import.
        let back = import_text(&db, "u", "Trip.md", &md).unwrap();
        assert_eq!(back.title, "Trip");
        assert_eq!(back.tags, vec!["summer", "travel"]);
        assert!(import_text(&db, "u", "x.pdf", "nope").is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn reindex_rebuilds_missing_rows() {
        let (db, path) = test_db(true);
        create(&db, "u", new("Alpha", "first")).unwrap();
        db.execute("DELETE FROM notes_fts", &[]).unwrap();
        assert_eq!(reindex_if_needed(&db).unwrap(), 1);
        assert_eq!(reindex_if_needed(&db).unwrap(), 0);
        assert_eq!(list(&db, "u", &ListQuery { q: Some("alpha".into()), ..Default::default() }).unwrap().len(), 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn home_files() {
        let home = std::env::temp_dir().join(format!("notes-home-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&home).unwrap();
        let p1 = save_into_home(&home, "Documents", "A.md", b"one").unwrap();
        let p2 = save_into_home(&home, "~/Documents/", "A.md", b"two").unwrap();
        assert_eq!(p1, "Documents/A.md");
        assert_eq!(p2, "Documents/A (1).md");
        assert!(save_into_home(&home, "../x", "A.md", b"").is_err());
        assert_eq!(read_from_home(&home, "Documents/A (1).md").unwrap(), ("A (1).md".into(), "two".into()));
        assert!(read_from_home(&home, "/etc/passwd").is_err());
        let _ = std::fs::remove_dir_all(home);
    }
}
