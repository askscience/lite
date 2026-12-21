//! Finding books on disk and keeping the library table in step.
//!
//! A scan walks the library folders ([`crate::paths::library_folders`]) for
//! EPUB, TXT, MD, CBZ and PDF files, parses the new and changed ones (off the
//! plugin's runtime thread) and records them. Books under a library folder
//! whose file is gone are marked missing (their positions and highlights stay
//! until the file comes back). Books opened from elsewhere stay as long as
//! their file exists. The window's list scans when the last scan of that
//! user is older than [`SCAN_EVERY`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use lite_compat::db::Db;
use lite_compat::errors::AppError;

use crate::book::{self, Format};
use crate::paths;
use crate::store::{self, BookRow, Scanned};

pub const SCAN_EVERY: Duration = Duration::from_secs(300);
const MAX_DEPTH: usize = 5;
const MAX_FILES: usize = 5000;

fn last_scans() -> &'static Mutex<HashMap<String, Instant>> {
    static S: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn scan_due(uid: &str) -> bool {
    let s = last_scans().lock().unwrap_or_else(|e| e.into_inner());
    s.get(uid).map(|t| t.elapsed() > SCAN_EVERY).unwrap_or(true)
}

fn mark_scanned(uid: &str) {
    last_scans().lock().unwrap_or_else(|e| e.into_inner()).insert(uid.to_string(), Instant::now());
}

fn file_stamp(path: &Path) -> Option<(i64, i64)> {
    let m = std::fs::metadata(path).ok()?;
    if !m.is_file() {
        return None;
    }
    let mtime = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
    Some((m.len() as i64, mtime))
}

/// Book files under `roots` (hidden folders skipped).
pub fn walk(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = roots.iter().map(|r| (r.clone(), 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((p, depth + 1));
                }
            } else if Format::from_path(&p).is_some() && out.len() < MAX_FILES {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// What parsing a file gave, ready to store.
pub struct Parsed {
    pub path: String,
    pub format: Format,
    pub meta: book::Meta,
    pub chapters: usize,
    pub has_cover: bool,
    pub size: i64,
    pub mtime: i64,
    pub error: String,
}

/// Parse one file (blocking).
pub fn parse_file(path: &Path) -> Option<Parsed> {
    let (size, mtime) = file_stamp(path)?;
    let format = Format::from_path(path)?;
    let path_s = path.to_string_lossy().into_owned();
    Some(match book::load(path) {
        Ok(l) => {
            let b = &l.book;
            let has_cover = b.cover.is_some();
            Parsed { path: path_s, format, meta: b.meta.clone(), chapters: b.chapters.len(), has_cover, size, mtime, error: String::new() }
        }
        Err(e) => Parsed {
            path: path_s,
            format,
            meta: book::Meta { title: book::title_from_path(path), ..Default::default() },
            chapters: 0,
            has_cover: false,
            size,
            mtime,
            error: e,
        },
    })
}

fn store_parsed(db: &Db, uid: &str, p: &Parsed, unhide: bool) -> Result<BookRow, AppError> {
    store::upsert(
        db,
        uid,
        &Scanned {
            path: &p.path,
            format: p.format.name(),
            meta: &p.meta,
            chapters: p.chapters,
            has_cover: p.has_cover,
            size: p.size,
            mtime: p.mtime,
            error: &p.error,
        },
        unhide,
    )
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ScanReport {
    pub found: usize,
    pub added: usize,
    pub updated: usize,
    pub missing: usize,
}

/// Scan the user's library folders.
pub async fn scan(db: &Db, uid: &str, home: &Path) -> Result<ScanReport, AppError> {
    let roots = paths::library_folders(home);
    let walk_roots = roots.clone();
    let files = tokio::task::spawn_blocking(move || walk(&walk_roots)).await.map_err(|e| AppError::Internal(format!("scan: {e}")))?;
    let known: HashMap<String, BookRow> = store::all_rows(db, uid)?.into_iter().map(|b| (b.path.clone(), b)).collect();
    let mut report = ScanReport { found: files.len(), ..Default::default() };
    let mut todo = Vec::new();
    for f in &files {
        let key = f.to_string_lossy().into_owned();
        let stamp = file_stamp(f);
        match (known.get(&key), stamp) {
            (Some(row), Some((size, mtime))) if row.size == size && row.mtime == mtime => {
                if row.missing {
                    store::set_missing(db, uid, &row.id, false)?;
                }
            }
            (row, Some(_)) => {
                if row.is_some() {
                    report.updated += 1;
                } else {
                    report.added += 1;
                }
                todo.push(f.clone());
            }
            _ => {}
        }
    }
    for chunk in todo.chunks(16) {
        let batch = chunk.to_vec();
        let parsed = tokio::task::spawn_blocking(move || batch.iter().filter_map(|p| parse_file(p)).collect::<Vec<_>>())
            .await
            .map_err(|e| AppError::Internal(format!("scan: {e}")))?;
        for p in &parsed {
            store_parsed(db, uid, p, false)?;
        }
    }
    // Gone files: missing when under a library folder or no longer on disk.
    let present: std::collections::HashSet<String> = files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
    for row in known.values() {
        if present.contains(&row.path) || row.missing {
            continue;
        }
        let p = Path::new(&row.path);
        let under_root = roots.iter().any(|r| p.starts_with(r));
        if under_root || !p.exists() {
            store::set_missing(db, uid, &row.id, true)?;
            report.missing += 1;
        }
    }
    mark_scanned(uid);
    Ok(report)
}

/// Add (or refresh) one file the user opened or imported.
pub async fn index_file(db: &Db, uid: &str, path: &Path) -> Result<BookRow, AppError> {
    let key = path.to_string_lossy().into_owned();
    if let (Some(row), Some((size, mtime))) = (store::by_path(db, uid, &key)?, file_stamp(path)) {
        if row.size == size && row.mtime == mtime && row.error.is_empty() {
            if row.hidden || row.missing {
                store::touch(db, uid, &row.id)?;
                store::set_missing(db, uid, &row.id, false)?;
                return store::get(db, uid, &row.id)?.ok_or_else(|| AppError::NotFound("book not found".into()));
            }
            return Ok(row);
        }
    }
    let p = path.to_path_buf();
    let parsed = tokio::task::spawn_blocking(move || parse_file(&p))
        .await
        .map_err(|e| AppError::Internal(format!("open: {e}")))?
        .ok_or_else(|| AppError::BadRequest(format!("{} is not a book file the reader opens", path.display())))?;
    if !parsed.error.is_empty() {
        return Err(AppError::BadRequest(format!("cannot open the book: {}", parsed.error)));
    }
    store_parsed(db, uid, &parsed, true)
}

/// Parse a file again and store what it gives, even when its size and date
/// did not change (a PDF whose reflowed conversion appeared). Title and
/// authors already set on the row are kept when the file has none better.
pub async fn refresh_file(db: &Db, uid: &str, path: &Path) -> Result<BookRow, AppError> {
    let p = path.to_path_buf();
    book::forget(path);
    let parsed = tokio::task::spawn_blocking(move || parse_file(&p))
        .await
        .map_err(|e| AppError::Internal(format!("open: {e}")))?
        .ok_or_else(|| AppError::BadRequest(format!("{} is not a book file the reader opens", path.display())))?;
    let before = store::by_path(db, uid, &parsed.path)?;
    let row = store_parsed(db, uid, &parsed, true)?;
    if let Some(b) = before {
        if b.identifier.starts_with("arXiv:") && (b.title != row.title || b.authors != row.authors || b.identifier != row.identifier) {
            store::set_meta(db, uid, &row.id, &b.title, &b.authors, &b.identifier)?;
        }
    }
    store::get(db, uid, &row.id)?.ok_or_else(|| AppError::NotFound("book not found".into()))
}

/// The parsed book behind a row (off the runtime thread on first open).
pub async fn load_row(row: &BookRow) -> Result<std::sync::Arc<book::Loaded>, AppError> {
    let path = PathBuf::from(&row.path);
    if !path.exists() {
        return Err(AppError::NotFound(format!("the file {} is gone", row.file_name())));
    }
    tokio::task::spawn_blocking(move || book::load(&path))
        .await
        .map_err(|e| AppError::Internal(format!("open: {e}")))?
        .map_err(AppError::BadRequest)
}

/// The loaded book and its chapter texts (computed off the runtime thread).
pub async fn load_with_texts(db: &Db, uid: &str, row: &BookRow) -> Result<std::sync::Arc<book::Loaded>, AppError> {
    let loaded = load_row(row).await?;
    let l2 = loaded.clone();
    let id = row.id.clone();
    let words = tokio::task::spawn_blocking(move || l2.texts(&id).iter().map(|t| t.words).sum::<usize>())
        .await
        .map_err(|e| AppError::Internal(format!("text: {e}")))?;
    if row.words as usize != words {
        store::set_words(db, uid, &row.id, words)?;
    }
    Ok(loaded)
}

/* ── Blocking forms (the Lite app and its MCP server have no async runtime) ── */

/// [`scan`] without a runtime: walks and parses on the calling thread (the
/// app calls it from a worker).
pub fn scan_blocking(db: &Db, uid: &str, home: &Path) -> Result<ScanReport, AppError> {
    let roots = paths::library_folders(home);
    let files = walk(&roots);
    let known: HashMap<String, BookRow> = store::all_rows(db, uid)?.into_iter().map(|b| (b.path.clone(), b)).collect();
    let mut report = ScanReport { found: files.len(), ..Default::default() };
    for f in &files {
        let key = f.to_string_lossy().into_owned();
        match (known.get(&key), file_stamp(f)) {
            (Some(row), Some((size, mtime))) if row.size == size && row.mtime == mtime => {
                if row.missing {
                    store::set_missing(db, uid, &row.id, false)?;
                }
            }
            (row, Some(_)) => {
                if row.is_some() {
                    report.updated += 1;
                } else {
                    report.added += 1;
                }
                if let Some(p) = parse_file(f) {
                    store_parsed(db, uid, &p, false)?;
                }
            }
            _ => {}
        }
    }
    let present: std::collections::HashSet<String> = files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
    for row in known.values() {
        if present.contains(&row.path) || row.missing {
            continue;
        }
        let p = Path::new(&row.path);
        if roots.iter().any(|r| p.starts_with(r)) || !p.exists() {
            store::set_missing(db, uid, &row.id, true)?;
            report.missing += 1;
        }
    }
    mark_scanned(uid);
    Ok(report)
}

/// [`index_file`] without a runtime.
pub fn index_file_blocking(db: &Db, uid: &str, path: &Path) -> Result<BookRow, AppError> {
    let key = path.to_string_lossy().into_owned();
    if let (Some(row), Some((size, mtime))) = (store::by_path(db, uid, &key)?, file_stamp(path)) {
        if row.size == size && row.mtime == mtime && row.error.is_empty() {
            if row.hidden || row.missing {
                store::touch(db, uid, &row.id)?;
                store::set_missing(db, uid, &row.id, false)?;
                return store::get(db, uid, &row.id)?.ok_or_else(|| AppError::NotFound("book not found".into()));
            }
            return Ok(row);
        }
    }
    let parsed = parse_file(path).ok_or_else(|| AppError::BadRequest(format!("{} is not a book file the reader opens", path.display())))?;
    if !parsed.error.is_empty() {
        return Err(AppError::BadRequest(format!("cannot open the book: {}", parsed.error)));
    }
    store_parsed(db, uid, &parsed, true)
}

/// [`refresh_file`] without a runtime.
pub fn refresh_file_blocking(db: &Db, uid: &str, path: &Path) -> Result<BookRow, AppError> {
    book::forget(path);
    let parsed = parse_file(path).ok_or_else(|| AppError::BadRequest(format!("{} is not a book file the reader opens", path.display())))?;
    let before = store::by_path(db, uid, &parsed.path)?;
    let row = store_parsed(db, uid, &parsed, true)?;
    if let Some(b) = before {
        if b.identifier.starts_with("arXiv:") && (b.title != row.title || b.authors != row.authors || b.identifier != row.identifier) {
            store::set_meta(db, uid, &row.id, &b.title, &b.authors, &b.identifier)?;
        }
    }
    store::get(db, uid, &row.id)?.ok_or_else(|| AppError::NotFound("book not found".into()))
}

/// [`load_row`] without a runtime.
pub fn load_row_blocking(row: &BookRow) -> Result<std::sync::Arc<book::Loaded>, AppError> {
    let path = PathBuf::from(&row.path);
    if !path.exists() {
        return Err(AppError::NotFound(format!("the file {} is gone", row.file_name())));
    }
    book::load(&path).map_err(AppError::BadRequest)
}

/// [`load_with_texts`] without a runtime.
pub fn load_with_texts_blocking(db: &Db, uid: &str, row: &BookRow) -> Result<std::sync::Arc<book::Loaded>, AppError> {
    let loaded = load_row_blocking(row)?;
    let words: usize = loaded.texts(&row.id).iter().map(|t| t.words).sum();
    if row.words as usize != words {
        store::set_words(db, uid, &row.id, words)?;
    }
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scan_adds_updates_and_marks_missing() {
        let home = tempfile::tempdir().unwrap();
        let books = home.path().join("Books");
        std::fs::create_dir_all(books.join("sub")).unwrap();
        let epub = book::tests::sample_epub(&books.join("sub"), "a.epub");
        std::fs::write(books.join("story.txt"), "Once upon a time.").unwrap();
        std::fs::write(books.join("ignore.docx"), "x").unwrap();
        let db = store::tests::test_db();
        let r = scan(&db, "u", home.path()).await.unwrap();
        assert_eq!((r.found, r.added), (2, 2));
        let list = store::list(&db, "u", &Default::default()).unwrap();
        assert_eq!(list.len(), 2);
        assert!(list.iter().any(|b| b.title == "The Test Book" && b.has_cover && b.chapters == 2));
        let r = scan(&db, "u", home.path()).await.unwrap();
        assert_eq!(r.added + r.updated, 0);
        std::fs::remove_file(&epub).unwrap();
        let r = scan(&db, "u", home.path()).await.unwrap();
        assert_eq!(r.missing, 1);
        assert_eq!(store::list(&db, "u", &Default::default()).unwrap().len(), 1);
        // Opening a file outside the library adds it.
        let other = book::tests::sample_epub(home.path(), "elsewhere.epub");
        let row = index_file(&db, "u", &other).await.unwrap();
        assert_eq!(row.title, "The Test Book");
        assert!(index_file(&db, "u", &home.path().join("nope.epub")).await.is_err());
    }

    #[test]
    fn blocking_scan_and_index_match_the_async_ones() {
        let home = tempfile::tempdir().unwrap();
        let books = home.path().join("Books");
        std::fs::create_dir_all(&books).unwrap();
        let epub = book::tests::sample_epub(&books, "a.epub");
        std::fs::write(books.join("story.txt"), "Once upon a time.").unwrap();
        let db = store::tests::test_db();
        let r = scan_blocking(&db, "u", home.path()).unwrap();
        assert_eq!((r.found, r.added), (2, 2));
        assert_eq!(scan_blocking(&db, "u", home.path()).unwrap().added, 0);
        std::fs::remove_file(&epub).unwrap();
        assert_eq!(scan_blocking(&db, "u", home.path()).unwrap().missing, 1);
        let other = book::tests::sample_epub(home.path(), "elsewhere.epub");
        let row = index_file_blocking(&db, "u", &other).unwrap();
        assert_eq!(row.title, "The Test Book");
        let loaded = load_with_texts_blocking(&db, "u", &row).unwrap();
        assert_eq!(loaded.book.chapters.len(), 2);
        assert!(store::get(&db, "u", &row.id).unwrap().unwrap().words > 0);
        assert!(index_file_blocking(&db, "u", &home.path().join("nope.epub")).is_err());
    }
}
