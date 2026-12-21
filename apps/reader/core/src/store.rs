//! The reader's store: every read and write of `reader_books`,
//! `reader_bookmarks`, `reader_highlights` and `reader_settings`, shared by
//! the routes and the agent tools so the window and the assistant behave
//! the same.

use serde_json::{json, Map, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_opt_text, as_text};

use crate::book::Meta;

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";
const COLS: &str = "id, path, format, title, authors, series, series_index, language, publisher, description, identifier, published, \
chapters, words, has_cover, size, mtime, hidden, missing, error, pos_chapter, pos_offset, pos_fraction, progress, finished, added_at, opened_at";

/// Highlight colours (the window maps each to a tint).
pub const COLORS: &[&str] = &["yellow", "green", "blue", "pink", "purple"];

fn real(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Text(s) => s.parse().ok(),
        _ => None,
    }
}

fn now_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub struct BookRow {
    pub id: String,
    pub path: String,
    pub format: String,
    pub title: String,
    pub authors: Vec<String>,
    pub series: String,
    pub series_index: Option<f64>,
    pub language: String,
    pub publisher: String,
    pub description: String,
    pub identifier: String,
    pub published: String,
    pub chapters: i64,
    pub words: i64,
    pub has_cover: bool,
    pub size: i64,
    pub mtime: i64,
    pub hidden: bool,
    pub missing: bool,
    pub error: String,
    pub pos_chapter: i64,
    pub pos_offset: i64,
    pub pos_fraction: f64,
    pub progress: f64,
    pub finished: bool,
    pub added_at: String,
    pub opened_at: Option<String>,
}

impl BookRow {
    fn from_row(r: &[Value]) -> Self {
        BookRow {
            id: as_text(&r[0]),
            path: as_text(&r[1]),
            format: as_text(&r[2]),
            title: as_text(&r[3]),
            authors: as_text(&r[4]).split("; ").filter(|s| !s.is_empty()).map(str::to_string).collect(),
            series: as_text(&r[5]),
            series_index: real(&r[6]),
            language: as_text(&r[7]),
            publisher: as_text(&r[8]),
            description: as_text(&r[9]),
            identifier: as_text(&r[10]),
            published: as_text(&r[11]),
            chapters: as_int(&r[12]),
            words: as_int(&r[13]),
            has_cover: as_int(&r[14]) != 0,
            size: as_int(&r[15]),
            mtime: as_int(&r[16]),
            hidden: as_int(&r[17]) != 0,
            missing: as_int(&r[18]) != 0,
            error: as_text(&r[19]),
            pos_chapter: as_int(&r[20]),
            pos_offset: as_int(&r[21]),
            pos_fraction: real(&r[22]).unwrap_or(0.0),
            progress: real(&r[23]).unwrap_or(0.0),
            finished: as_int(&r[24]) != 0,
            added_at: as_text(&r[25]),
            opened_at: as_opt_text(&r[26]).filter(|s| !s.is_empty()),
        }
    }

    /// `chapter:offset`, the book location format.
    pub fn location(&self) -> String {
        format!("{}:{}", self.pos_chapter, self.pos_offset)
    }

    /// A paper: saved from arXiv (its identifier) or kept in `Books/Papers`.
    pub fn is_paper(&self) -> bool {
        self.identifier.starts_with("arXiv:") || std::path::Path::new(&self.path).parent().and_then(|p| p.file_name()).is_some_and(|n| n == "Papers")
    }

    pub fn file_name(&self) -> String {
        std::path::Path::new(&self.path).file_name().and_then(|s| s.to_str()).unwrap_or("").to_string()
    }

    /// What the window shows in the library.
    pub fn summary_json(&self) -> Json {
        json!({
            "book_id": self.id,
            "title": self.title,
            "authors": self.authors,
            "series": self.series,
            "series_index": self.series_index,
            "language": self.language,
            "format": self.format,
            "file_name": self.file_name(),
            "has_cover": self.has_cover,
            "cover_url": if self.has_cover { Json::String(format!("/api/reader/books/{}/cover?v={}", self.id, self.mtime)) } else { Json::Null },
            "progress": (self.progress * 1000.0).round() / 1000.0,
            "finished": self.finished,
            "location": self.location(),
            "chapter": self.pos_chapter,
            "offset": self.pos_offset,
            "fraction": self.pos_fraction,
            "added_at": self.added_at,
            "opened_at": self.opened_at,
            "missing": self.missing,
            "error": self.error,
            "paper": self.is_paper(),
        })
    }

    /// The full form (the reading view's header).
    pub fn full_json(&self) -> Json {
        let mut v = self.summary_json();
        v["publisher"] = json!(self.publisher);
        v["description"] = json!(self.description);
        v["identifier"] = json!(self.identifier);
        v["published"] = json!(self.published);
        v["size"] = json!(self.size);
        v["words"] = json!(self.words);
        v["chapters"] = json!(self.chapters);
        v
    }
}

/* ── Books ────────────────────────────────────────────────── */

pub fn get(db: &Db, uid: &str, id: &str) -> Result<Option<BookRow>, AppError> {
    let rows = db.query(&format!("SELECT {COLS} FROM reader_books WHERE user_id = ?1 AND id = ?2"), &[Value::text(uid), Value::text(id)])?;
    Ok(rows.first().map(|r| BookRow::from_row(r)))
}

pub fn by_path(db: &Db, uid: &str, path: &str) -> Result<Option<BookRow>, AppError> {
    let rows = db.query(&format!("SELECT {COLS} FROM reader_books WHERE user_id = ?1 AND path = ?2"), &[Value::text(uid), Value::text(path)])?;
    Ok(rows.first().map(|r| BookRow::from_row(r)))
}

pub fn all_rows(db: &Db, uid: &str) -> Result<Vec<BookRow>, AppError> {
    let rows = db.query(&format!("SELECT {COLS} FROM reader_books WHERE user_id = ?1"), &[Value::text(uid)])?;
    Ok(rows.iter().map(|r| BookRow::from_row(r)).collect())
}

/// What a scan or an open found in a file.
pub struct Scanned<'a> {
    pub path: &'a str,
    pub format: &'a str,
    pub meta: &'a Meta,
    pub chapters: usize,
    pub has_cover: bool,
    pub size: i64,
    pub mtime: i64,
    pub error: &'a str,
}

/// Insert or refresh a book; `unhide` brings back a book the user removed
/// from the library (they opened or imported it again).
pub fn upsert(db: &Db, uid: &str, s: &Scanned<'_>, unhide: bool) -> Result<BookRow, AppError> {
    let m = s.meta;
    let params = [
        Value::text(s.format),
        Value::text(&m.title),
        Value::text(m.authors.join("; ")),
        Value::text(m.series.clone().unwrap_or_default()),
        m.series_index.map(|v| Value::Text(v.to_string())).unwrap_or(Value::Null),
        Value::text(&m.language),
        Value::text(&m.publisher),
        Value::text(m.description.chars().take(4000).collect::<String>()),
        Value::text(&m.identifier),
        Value::text(&m.published),
        Value::Int(s.chapters as i64),
        Value::Int(s.has_cover as i64),
        Value::Int(s.size),
        Value::Int(s.mtime),
        Value::text(s.error),
        Value::text(uid),
        Value::text(s.path),
    ];
    if let Some(existing) = by_path(db, uid, s.path)? {
        let mut p = params.to_vec();
        p.push(Value::Int(if unhide { 0 } else { existing.hidden as i64 }));
        db.execute(
            "UPDATE reader_books SET format = ?1, title = ?2, authors = ?3, series = ?4, series_index = ?5, language = ?6, publisher = ?7, \
             description = ?8, identifier = ?9, published = ?10, chapters = ?11, has_cover = ?12, size = ?13, mtime = ?14, error = ?15, \
             missing = 0, hidden = ?18, words = CASE WHEN mtime = ?14 THEN words ELSE 0 END WHERE user_id = ?16 AND path = ?17",
            &p,
        )?;
    } else {
        let mut p = params.to_vec();
        p.push(Value::text(now_id()));
        db.execute(
            "INSERT INTO reader_books (format, title, authors, series, series_index, language, publisher, description, identifier, published, \
             chapters, has_cover, size, mtime, error, user_id, path, id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            &p,
        )?;
    }
    let row = by_path(db, uid, s.path)?.ok_or_else(|| AppError::Internal("book not saved".into()))?;
    crate::search::changed(db, uid, &row.id);
    Ok(row)
}

pub fn set_missing(db: &Db, uid: &str, id: &str, missing: bool) -> Result<(), AppError> {
    db.execute("UPDATE reader_books SET missing = ?3 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id), Value::Int(missing as i64)])?;
    crate::search::changed(db, uid, id);
    Ok(())
}

pub fn set_words(db: &Db, uid: &str, id: &str, words: usize) -> Result<(), AppError> {
    db.execute("UPDATE reader_books SET words = ?3 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id), Value::Int(words as i64)])?;
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct ListQuery {
    pub q: Option<String>,
    /// recent | title | author | added | progress
    pub sort: Option<String>,
    /// all | reading | unread | finished
    pub filter: Option<String>,
    pub limit: Option<usize>,
}

fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// Title, authors and identifier from a source that knows them better than
/// the file (an arXiv paper saved as a PDF).
pub fn set_meta(db: &Db, uid: &str, id: &str, title: &str, authors: &[String], identifier: &str) -> Result<(), AppError> {
    if !title.trim().is_empty() {
        db.execute("UPDATE reader_books SET title = ?3 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id), Value::text(title.trim())])?;
    }
    if !authors.is_empty() {
        db.execute("UPDATE reader_books SET authors = ?3 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id), Value::text(authors.join("; "))])?;
    }
    if !identifier.is_empty() {
        db.execute("UPDATE reader_books SET identifier = ?3 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id), Value::text(identifier)])?;
    }
    crate::search::changed(db, uid, id);
    Ok(())
}

/// The library: visible books, filtered and sorted.
pub fn list(db: &Db, uid: &str, q: &ListQuery) -> Result<Vec<BookRow>, AppError> {
    let mut rows: Vec<BookRow> = all_rows(db, uid)?.into_iter().filter(|b| !b.hidden && !b.missing).collect();
    if let Some(query) = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let words: Vec<String> = fold(query).split_whitespace().map(str::to_string).collect();
        rows.retain(|b| {
            let hay = fold(&format!("{} {} {} {}", b.title, b.authors.join(" "), b.series, b.file_name()));
            words.iter().all(|w| hay.contains(w))
        });
    }
    match q.filter.as_deref() {
        Some("reading") => rows.retain(|b| b.progress > 0.0 && !b.finished),
        Some("unread") => rows.retain(|b| b.progress <= 0.0 && b.opened_at.is_none()),
        Some("finished") => rows.retain(|b| b.finished),
        Some("papers") => rows.retain(|b| b.is_paper()),
        _ => {}
    }
    let key = |b: &BookRow| fold(b.title.trim_start_matches(|c: char| !c.is_alphanumeric()));
    match q.sort.as_deref().unwrap_or("recent") {
        "title" => rows.sort_by_key(key),
        "author" => rows.sort_by(|a, b| {
            let fa = fold(a.authors.first().map(String::as_str).unwrap_or("~"));
            let fb = fold(b.authors.first().map(String::as_str).unwrap_or("~"));
            fa.cmp(&fb)
                .then_with(|| a.series.cmp(&b.series))
                .then_with(|| a.series_index.partial_cmp(&b.series_index).unwrap_or(std::cmp::Ordering::Equal))
                .then_with(|| key(a).cmp(&key(b)))
        }),
        "added" => rows.sort_by(|a, b| b.added_at.cmp(&a.added_at)),
        "progress" => rows.sort_by(|a, b| b.progress.partial_cmp(&a.progress).unwrap_or(std::cmp::Ordering::Equal)),
        _ => rows.sort_by(|a, b| b.opened_at.cmp(&a.opened_at).then_with(|| b.added_at.cmp(&a.added_at))),
    }
    if let Some(l) = q.limit {
        rows.truncate(l);
    }
    Ok(rows)
}

/// The book the user read last (the assistant's default target).
pub fn current(db: &Db, uid: &str) -> Result<Option<BookRow>, AppError> {
    let rows = db.query(
        &format!("SELECT {COLS} FROM reader_books WHERE user_id = ?1 AND hidden = 0 AND opened_at IS NOT NULL ORDER BY opened_at DESC LIMIT 1"),
        &[Value::text(uid)],
    )?;
    Ok(rows.first().map(|r| BookRow::from_row(r)))
}

/// A book named by id, exact title, or words of its title/author.
pub fn resolve(db: &Db, uid: &str, key: &str) -> Result<BookRow, AppError> {
    let key = key.trim();
    if let Some(b) = get(db, uid, key)? {
        return Ok(b);
    }
    let hits = list(db, uid, &ListQuery { q: Some(key.to_string()), ..Default::default() })?;
    let exact = hits.iter().find(|b| fold(&b.title) == fold(key));
    exact.or(hits.first()).cloned().ok_or_else(|| AppError::NotFound(format!("no book matches \"{key}\" (use reader_library to list them)")))
}

pub struct Position {
    pub chapter: i64,
    pub offset: i64,
    pub fraction: f64,
    pub progress: f64,
}

pub fn set_position(db: &Db, uid: &str, id: &str, p: &Position) -> Result<BookRow, AppError> {
    let finished = p.progress >= 0.995;
    // Reading a removed book brings it back to the library (and the search).
    let was_hidden = get(db, uid, id)?.is_some_and(|b| b.hidden);
    let n = db.execute(
        &format!(
            "UPDATE reader_books SET pos_chapter = ?3, pos_offset = ?4, pos_fraction = ?5, progress = ?6, \
             finished = CASE WHEN ?7 = 1 THEN 1 ELSE finished END, opened_at = {NOW}, hidden = 0 WHERE user_id = ?1 AND id = ?2"
        ),
        &[
            Value::text(uid),
            Value::text(id),
            Value::Int(p.chapter.max(0)),
            Value::Int(p.offset.max(0)),
            Value::Text(p.fraction.clamp(0.0, 1.0).to_string()),
            Value::Text(p.progress.clamp(0.0, 1.0).to_string()),
            Value::Int(finished as i64),
        ],
    )?;
    if n == 0 {
        return Err(AppError::NotFound("book not found".into()));
    }
    if was_hidden {
        crate::search::changed(db, uid, id);
    }
    get(db, uid, id)?.ok_or_else(|| AppError::NotFound("book not found".into()))
}

pub fn set_finished(db: &Db, uid: &str, id: &str, finished: bool) -> Result<BookRow, AppError> {
    db.execute("UPDATE reader_books SET finished = ?3 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id), Value::Int(finished as i64)])?;
    get(db, uid, id)?.ok_or_else(|| AppError::NotFound("book not found".into()))
}

/// Mark the book opened now (without moving its position).
pub fn touch(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    db.execute(&format!("UPDATE reader_books SET opened_at = {NOW}, hidden = 0 WHERE user_id = ?1 AND id = ?2"), &[Value::text(uid), Value::text(id)])?;
    crate::search::changed(db, uid, id);
    Ok(())
}

/// Remove from the library. The record stays hidden (a later scan does not
/// bring it back, its highlights are kept) unless `purge`.
pub fn remove(db: &Db, uid: &str, id: &str, purge: bool) -> Result<bool, AppError> {
    let n = if purge {
        db.execute("DELETE FROM reader_bookmarks WHERE user_id = ?1 AND book_id = ?2", &[Value::text(uid), Value::text(id)])?;
        db.execute("DELETE FROM reader_highlights WHERE user_id = ?1 AND book_id = ?2", &[Value::text(uid), Value::text(id)])?;
        db.execute("DELETE FROM reader_books WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id)])?
    } else {
        db.execute("UPDATE reader_books SET hidden = 1 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id)])?
    };
    if purge {
        crate::search::gone(uid, id);
    } else {
        crate::search::changed(db, uid, id);
    }
    Ok(n > 0)
}

/* ── Bookmarks ────────────────────────────────────────────── */

pub fn bookmarks(db: &Db, uid: &str, book_id: &str) -> Result<Vec<Json>, AppError> {
    let rows = db.query(
        "SELECT id, chapter, offset, progress, label, excerpt, created_at FROM reader_bookmarks WHERE user_id = ?1 AND book_id = ?2 ORDER BY chapter, offset",
        &[Value::text(uid), Value::text(book_id)],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            json!({
                "bookmark_id": as_text(&r[0]),
                "chapter": as_int(&r[1]),
                "offset": as_int(&r[2]),
                "location": format!("{}:{}", as_int(&r[1]), as_int(&r[2])),
                "progress": real(&r[3]).unwrap_or(0.0),
                "label": as_text(&r[4]),
                "excerpt": as_text(&r[5]),
                "created_at": as_text(&r[6]),
            })
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
pub fn add_bookmark(db: &Db, uid: &str, book_id: &str, chapter: i64, offset: i64, progress: f64, label: &str, excerpt: &str) -> Result<Json, AppError> {
    let id = now_id();
    db.execute(
        "INSERT INTO reader_bookmarks (id, user_id, book_id, chapter, offset, progress, label, excerpt) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(book_id),
            Value::Int(chapter.max(0)),
            Value::Int(offset.max(0)),
            Value::Text(progress.clamp(0.0, 1.0).to_string()),
            Value::text(label.chars().take(200).collect::<String>()),
            Value::text(excerpt.chars().take(300).collect::<String>()),
        ],
    )?;
    crate::search::changed(db, uid, book_id);
    bookmarks(db, uid, book_id)?
        .into_iter()
        .find(|b| b["bookmark_id"] == id)
        .ok_or_else(|| AppError::Internal("bookmark not saved".into()))
}

pub fn delete_bookmark(db: &Db, uid: &str, id: &str) -> Result<bool, AppError> {
    let book = db.query("SELECT book_id FROM reader_bookmarks WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id)])?;
    let n = db.execute("DELETE FROM reader_bookmarks WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id)])?;
    if let Some(r) = book.first() {
        crate::search::changed(db, uid, &as_text(&r[0]));
    }
    Ok(n > 0)
}

/* ── Highlights ───────────────────────────────────────────── */

const HL_COLS: &str = "id, book_id, chapter, start_offset, end_offset, quote, note, color, created_at, updated_at";

fn hl_json(r: &[Value]) -> Json {
    json!({
        "highlight_id": as_text(&r[0]),
        "book_id": as_text(&r[1]),
        "chapter": as_int(&r[2]),
        "start": as_int(&r[3]),
        "end": as_int(&r[4]),
        "location": format!("{}:{}", as_int(&r[2]), as_int(&r[3])),
        "quote": as_text(&r[5]),
        "note": as_text(&r[6]),
        "color": as_text(&r[7]),
        "created_at": as_text(&r[8]),
        "updated_at": as_text(&r[9]),
    })
}

pub fn highlights(db: &Db, uid: &str, book_id: Option<&str>) -> Result<Vec<Json>, AppError> {
    let rows = match book_id {
        Some(b) => db.query(
            &format!("SELECT {HL_COLS} FROM reader_highlights WHERE user_id = ?1 AND book_id = ?2 ORDER BY chapter, start_offset"),
            &[Value::text(uid), Value::text(b)],
        )?,
        None => db.query(&format!("SELECT {HL_COLS} FROM reader_highlights WHERE user_id = ?1 ORDER BY updated_at DESC"), &[Value::text(uid)])?,
    };
    Ok(rows.iter().map(|r| hl_json(r)).collect())
}

pub fn get_highlight(db: &Db, uid: &str, id: &str) -> Result<Option<Json>, AppError> {
    let rows = db.query(&format!("SELECT {HL_COLS} FROM reader_highlights WHERE user_id = ?1 AND id = ?2"), &[Value::text(uid), Value::text(id)])?;
    Ok(rows.first().map(|r| hl_json(r)))
}

pub fn color_or_default(c: Option<&str>) -> String {
    c.filter(|c| COLORS.contains(c)).unwrap_or("yellow").to_string()
}

pub struct NewHighlight<'a> {
    pub chapter: i64,
    pub start: i64,
    pub end: i64,
    pub quote: &'a str,
    pub note: &'a str,
    pub color: &'a str,
}

pub fn add_highlight(db: &Db, uid: &str, book_id: &str, h: &NewHighlight<'_>) -> Result<Json, AppError> {
    if h.quote.trim().is_empty() || h.end <= h.start {
        return Err(AppError::BadRequest("a highlight needs some selected text".into()));
    }
    let id = now_id();
    db.execute(
        "INSERT INTO reader_highlights (id, user_id, book_id, chapter, start_offset, end_offset, quote, note, color) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(book_id),
            Value::Int(h.chapter.max(0)),
            Value::Int(h.start.max(0)),
            Value::Int(h.end.max(0)),
            Value::text(h.quote.chars().take(5000).collect::<String>()),
            Value::text(h.note.chars().take(5000).collect::<String>()),
            Value::text(color_or_default(Some(h.color))),
        ],
    )?;
    crate::search::changed(db, uid, book_id);
    get_highlight(db, uid, &id)?.ok_or_else(|| AppError::Internal("highlight not saved".into()))
}

pub fn update_highlight(db: &Db, uid: &str, id: &str, note: Option<&str>, color: Option<&str>) -> Result<Json, AppError> {
    let cur = get_highlight(db, uid, id)?.ok_or_else(|| AppError::NotFound("highlight not found".into()))?;
    let note = note.map(|n| n.chars().take(5000).collect::<String>()).unwrap_or_else(|| cur["note"].as_str().unwrap_or("").to_string());
    let color = match color {
        Some(c) => color_or_default(Some(c)),
        None => cur["color"].as_str().unwrap_or("yellow").to_string(),
    };
    db.execute(
        &format!("UPDATE reader_highlights SET note = ?3, color = ?4, updated_at = {NOW} WHERE user_id = ?1 AND id = ?2"),
        &[Value::text(uid), Value::text(id), Value::text(note), Value::text(color)],
    )?;
    crate::search::changed(db, uid, cur["book_id"].as_str().unwrap_or(""));
    get_highlight(db, uid, id)?.ok_or_else(|| AppError::NotFound("highlight not found".into()))
}

pub fn delete_highlight(db: &Db, uid: &str, id: &str) -> Result<bool, AppError> {
    let cur = get_highlight(db, uid, id)?;
    let n = db.execute("DELETE FROM reader_highlights WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id)])?;
    if let Some(h) = cur {
        crate::search::changed(db, uid, h["book_id"].as_str().unwrap_or(""));
    }
    Ok(n > 0)
}

/// Highlights and notes of a book as a markdown document.
pub fn export_markdown(book: &BookRow, highlights: &[Json], chapter_titles: &[String]) -> String {
    let mut out = format!("# {}\n\n", book.title);
    if !book.authors.is_empty() {
        out.push_str(&format!("*{}*\n\n", book.authors.join(", ")));
    }
    let mut last_chapter = -1i64;
    for h in highlights {
        let ch = h["chapter"].as_i64().unwrap_or(0);
        if ch != last_chapter {
            let title = chapter_titles.get(ch as usize).cloned().filter(|t| !t.is_empty()).unwrap_or_else(|| format!("Chapter {}", ch + 1));
            out.push_str(&format!("## {title}\n\n"));
            last_chapter = ch;
        }
        let quote = h["quote"].as_str().unwrap_or("").trim();
        for line in quote.lines() {
            out.push_str("> ");
            out.push_str(line.trim());
            out.push('\n');
        }
        out.push('\n');
        let note = h["note"].as_str().unwrap_or("").trim();
        if !note.is_empty() {
            out.push_str(note);
            out.push_str("\n\n");
        }
    }
    if highlights.is_empty() {
        out.push_str("_No highlights yet._\n");
    }
    out
}

/* ── Settings ─────────────────────────────────────────────── */

/// The defaults; stored settings are merged over them.
pub fn default_settings() -> Json {
    json!({
        "theme": "auto",        // auto | light | sepia | dark
        "font": "book",         // book | serif | sans | mono
        "size": 100,            // percent, 70..200
        "line_height": 1.5,     // 1.0..2.4
        "margins": "normal",    // narrow | normal | wide
        "layout": "paged",      // paged | scroll
        "justify": false,
        "publisher_styles": true,
    })
}

/// Clamp and validate one patch over `base`.
pub fn merge_settings(base: &Json, patch: &Json) -> Json {
    let mut out = base.as_object().cloned().unwrap_or_default();
    let Some(p) = patch.as_object() else { return Json::Object(out) };
    let pick = |k: &str, allowed: &[&str], out: &mut Map<String, Json>| {
        if let Some(v) = p.get(k).and_then(|v| v.as_str()) {
            if allowed.contains(&v) {
                out.insert(k.into(), json!(v));
            }
        }
    };
    pick("theme", &["auto", "light", "sepia", "dark"], &mut out);
    pick("font", &["book", "serif", "sans", "mono"], &mut out);
    pick("margins", &["narrow", "normal", "wide"], &mut out);
    pick("layout", &["paged", "scroll"], &mut out);
    if let Some(v) = p.get("size").and_then(|v| v.as_f64()) {
        out.insert("size".into(), json!((v.round() as i64).clamp(70, 200)));
    }
    if let Some(v) = p.get("line_height").and_then(|v| v.as_f64()) {
        out.insert("line_height".into(), json!(((v * 10.0).round() / 10.0).clamp(1.0, 2.4)));
    }
    for k in ["justify", "publisher_styles"] {
        if let Some(v) = p.get(k).and_then(|v| v.as_bool()) {
            out.insert(k.into(), json!(v));
        }
    }
    Json::Object(out)
}

pub fn settings(db: &Db, uid: &str) -> Result<Json, AppError> {
    let rows = db.query("SELECT settings FROM reader_settings WHERE user_id = ?1", &[Value::text(uid)])?;
    let stored: Json = rows.first().and_then(|r| serde_json::from_str(&as_text(&r[0])).ok()).unwrap_or(json!({}));
    Ok(merge_settings(&default_settings(), &stored))
}

pub fn save_settings(db: &Db, uid: &str, patch: &Json) -> Result<Json, AppError> {
    let next = merge_settings(&settings(db, uid)?, patch);
    db.execute(
        &format!("INSERT INTO reader_settings (user_id, settings) VALUES (?1, ?2) ON CONFLICT(user_id) DO UPDATE SET settings = ?2, updated_at = {NOW}"),
        &[Value::text(uid), Value::text(next.to_string())],
    )?;
    Ok(next)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn test_db() -> Db {
        let path = std::env::temp_dir().join(format!("reader-test-{}.db", uuid::Uuid::new_v4()));
        let db = Db::open(path.to_str().unwrap()).unwrap();
        for sql in [include_str!("../migrations/001_init.sql"), include_str!("../migrations/002_discover.sql"), include_str!("../migrations/003_arxiv.sql")] {
            let no_comments: String = sql.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
            for stmt in no_comments.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                db.execute(stmt, &[]).unwrap();
            }
        }
        db
    }

    fn add(db: &Db, path: &str, title: &str, author: &str) -> BookRow {
        let meta = Meta { title: title.into(), authors: vec![author.into()], ..Default::default() };
        upsert(db, "u", &Scanned { path, format: "epub", meta: &meta, chapters: 3, has_cover: false, size: 1, mtime: 1, error: "" }, false).unwrap()
    }

    #[test]
    fn library_list_resolve_position() {
        let db = test_db();
        let a = add(&db, "/b/a.epub", "Il Nome della Rosa", "Umberto Eco");
        let b = add(&db, "/b/b.epub", "Dune", "Frank Herbert");
        assert_eq!(list(&db, "u", &ListQuery { sort: Some("title".into()), ..Default::default() }).unwrap()[0].id, b.id);
        assert_eq!(list(&db, "u", &ListQuery { q: Some("eco rosa".into()), ..Default::default() }).unwrap().len(), 1);
        assert_eq!(resolve(&db, "u", "dune").unwrap().id, b.id);
        assert_eq!(resolve(&db, "u", &a.id).unwrap().id, a.id);
        assert!(resolve(&db, "u", "nothing here").is_err());
        assert!(current(&db, "u").unwrap().is_none());
        let p = set_position(&db, "u", &a.id, &Position { chapter: 2, offset: 40, fraction: 0.5, progress: 0.7 }).unwrap();
        assert_eq!(p.location(), "2:40");
        assert_eq!(current(&db, "u").unwrap().unwrap().id, a.id);
        assert_eq!(list(&db, "u", &ListQuery { filter: Some("reading".into()), ..Default::default() }).unwrap().len(), 1);
        // Papers: in Books/Papers, or saved from arXiv (identifier).
        let paper = add(&db, "/h/Books/Papers/x.pdf", "A Paper", "Ann");
        let c = add(&db, "/b/c.epub", "Saved", "Bob");
        set_meta(&db, "u", &c.id, "Saved paper", &[], "arXiv:2612.06311v1").unwrap();
        let papers: Vec<String> = list(&db, "u", &ListQuery { filter: Some("papers".into()), ..Default::default() }).unwrap().into_iter().map(|b| b.id).collect();
        assert_eq!(papers.len(), 2);
        assert!(papers.contains(&paper.id) && papers.contains(&c.id));
        assert_eq!(get(&db, "u", &c.id).unwrap().unwrap().title, "Saved paper");
        assert!(get(&db, "u", &c.id).unwrap().unwrap().summary_json()["paper"].as_bool().unwrap());
        // A rescan keeps the position.
        let again = add(&db, "/b/a.epub", "Il nome della rosa", "Umberto Eco");
        assert_eq!(again.id, a.id);
        assert_eq!(again.pos_chapter, 2);
        assert!(remove(&db, "u", &a.id, false).unwrap());
        assert_eq!(list(&db, "u", &ListQuery::default()).unwrap().len(), 3);
        assert!(add(&db, "/b/a.epub", "x", "y").hidden, "a scan does not bring back a removed book");
    }

    #[test]
    fn highlights_bookmarks_export() {
        let db = test_db();
        let a = add(&db, "/b/a.epub", "Book", "Me");
        let h = add_highlight(&db, "u", &a.id, &NewHighlight { chapter: 1, start: 5, end: 10, quote: "hello", note: "", color: "nope" }).unwrap();
        assert_eq!(h["color"], "yellow");
        let id = h["highlight_id"].as_str().unwrap().to_string();
        let h2 = update_highlight(&db, "u", &id, Some("my note"), Some("blue")).unwrap();
        assert_eq!(h2["note"], "my note");
        assert_eq!(h2["color"], "blue");
        assert!(add_highlight(&db, "u", &a.id, &NewHighlight { chapter: 0, start: 3, end: 3, quote: "", note: "", color: "" }).is_err());
        let md = export_markdown(&a, &highlights(&db, "u", Some(&a.id)).unwrap(), &["Intro".into(), "Second".into()]);
        assert!(md.contains("# Book") && md.contains("## Second") && md.contains("> hello") && md.contains("my note"), "{md}");
        let bm = add_bookmark(&db, "u", &a.id, 2, 7, 0.4, "", "It was").unwrap();
        assert_eq!(bm["location"], "2:7");
        assert!(delete_bookmark(&db, "u", bm["bookmark_id"].as_str().unwrap()).unwrap());
        assert!(delete_highlight(&db, "u", &id).unwrap());
    }

    #[test]
    fn settings_merge_and_clamp() {
        let db = test_db();
        assert_eq!(settings(&db, "u").unwrap()["theme"], "auto");
        let s = save_settings(&db, "u", &json!({ "theme": "sepia", "size": 900, "line_height": 1.77, "font": "comic", "justify": true })).unwrap();
        assert_eq!(s["theme"], "sepia");
        assert_eq!(s["size"], 200);
        assert_eq!(s["line_height"], 1.8);
        assert_eq!(s["font"], "book");
        assert_eq!(settings(&db, "u").unwrap()["justify"], true);
    }
}
