//! Discover's tables: the user's OPDS catalogues (`reader_catalogs`) and the
//! books downloaded from a source (`reader_downloads`).

use std::collections::HashMap;

use serde_json::{json, Value as Json};
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_text;

use super::crypto;

#[derive(Debug, Clone, PartialEq)]
pub struct Catalog {
    pub id: String,
    pub title: String,
    pub url: String,
    pub username: String,
    /// Decrypted; only filled by [`get`].
    pub password: String,
    pub has_password: bool,
    pub search_template: String,
}

impl Catalog {
    /// What the window and the tools see: never the password.
    pub fn public_json(&self) -> Json {
        let host = url::Url::parse(&self.url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        json!({
            "catalog_id": self.id,
            "title": self.title,
            "url": self.url,
            "host": host,
            "username": self.username,
            "has_password": self.has_password,
            "searchable": !self.search_template.is_empty(),
        })
    }

    pub fn auth(&self) -> Option<(String, String)> {
        (!self.username.is_empty() || !self.password.is_empty()).then(|| (self.username.clone(), self.password.clone()))
    }
}

const COLS: &str = "id, title, url, username, password, search_template";

fn from_row(r: &[Value], decrypt: bool) -> Result<Catalog, AppError> {
    let stored = as_text(&r[4]);
    Ok(Catalog {
        id: as_text(&r[0]),
        title: as_text(&r[1]),
        url: as_text(&r[2]),
        username: as_text(&r[3]),
        has_password: !stored.is_empty(),
        password: if decrypt { crypto::decrypt(&stored)? } else { String::new() },
        search_template: as_text(&r[5]),
    })
}

pub fn list(db: &Db, uid: &str) -> Result<Vec<Catalog>, AppError> {
    let rows = db.query(&format!("SELECT {COLS} FROM reader_catalogs WHERE user_id = ?1 ORDER BY created_at, title"), &[Value::text(uid)])?;
    rows.iter().map(|r| from_row(r, false)).collect()
}

/// A catalogue with its password decrypted (for fetching only).
pub fn get(db: &Db, uid: &str, id: &str) -> Result<Option<Catalog>, AppError> {
    let rows = db.query(&format!("SELECT {COLS} FROM reader_catalogs WHERE user_id = ?1 AND id = ?2"), &[Value::text(uid), Value::text(id)])?;
    rows.first().map(|r| from_row(r, true)).transpose()
}

/// A catalogue named by id, (part of) its title, or its host.
pub fn resolve(db: &Db, uid: &str, key: &str) -> Result<Catalog, AppError> {
    let k = key.trim().to_lowercase();
    let all = list(db, uid)?;
    let found = all
        .iter()
        .find(|c| c.id == key.trim())
        .or_else(|| all.iter().find(|c| c.title.to_lowercase() == k))
        .or_else(|| all.iter().find(|c| c.title.to_lowercase().contains(&k) || c.url.to_lowercase().contains(&k)));
    match found {
        Some(c) => get(db, uid, &c.id)?.ok_or_else(|| AppError::NotFound("catalogue not found".into())),
        None => Err(AppError::NotFound(format!("no catalogue matches \"{key}\""))),
    }
}

pub fn insert(db: &Db, uid: &str, title: &str, url: &str, username: &str, password: &str, search_template: &str) -> Result<Catalog, AppError> {
    if !db.query("SELECT id FROM reader_catalogs WHERE user_id = ?1 AND url = ?2", &[Value::text(uid), Value::text(url)])?.is_empty() {
        return Err(AppError::BadRequest("this catalogue is already in the list".into()));
    }
    let id = uuid::Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO reader_catalogs (id, user_id, title, url, username, password, search_template) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(title),
            Value::text(url),
            Value::text(username),
            Value::text(crypto::encrypt(password)?),
            Value::text(search_template),
        ],
    )?;
    get(db, uid, &id)?.ok_or_else(|| AppError::Internal("catalogue not saved".into()))
}

/// Change the title and, when given, the credentials.
pub fn update(db: &Db, uid: &str, id: &str, title: Option<&str>, username: Option<&str>, password: Option<&str>) -> Result<Catalog, AppError> {
    if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty()) {
        db.execute("UPDATE reader_catalogs SET title = ?3 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id), Value::text(t)])?;
    }
    if let Some(u) = username {
        db.execute("UPDATE reader_catalogs SET username = ?3 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id), Value::text(u.trim())])?;
    }
    if let Some(p) = password {
        db.execute("UPDATE reader_catalogs SET password = ?3 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id), Value::text(crypto::encrypt(p)?)])?;
    }
    get(db, uid, id)?.ok_or_else(|| AppError::NotFound("catalogue not found".into()))
}

pub fn set_search_template(db: &Db, uid: &str, id: &str, template: &str) -> Result<(), AppError> {
    db.execute("UPDATE reader_catalogs SET search_template = ?3 WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id), Value::text(template)])?;
    Ok(())
}

pub fn remove(db: &Db, uid: &str, id: &str) -> Result<bool, AppError> {
    let n = db.execute("DELETE FROM reader_catalogs WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id)])?;
    Ok(n > 0)
}

/* ── Downloads ────────────────────────────────────────────── */

pub fn record_download(db: &Db, uid: &str, source: &str, source_id: &str, book_id: &str, url: &str) -> Result<(), AppError> {
    db.execute("DELETE FROM reader_downloads WHERE user_id = ?1 AND source = ?2 AND source_id = ?3", &[Value::text(uid), Value::text(source), Value::text(source_id)])?;
    db.execute(
        "INSERT INTO reader_downloads (id, user_id, source, source_id, book_id, url) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        &[Value::text(uuid::Uuid::new_v4().to_string()), Value::text(uid), Value::text(source), Value::text(source_id), Value::text(book_id), Value::text(url)],
    )?;
    Ok(())
}

/// The book downloaded from `source`/`source_id`, if it is still a book in
/// the library (removed books and deleted files do not count).
pub fn downloaded_book(db: &Db, uid: &str, source: &str, source_id: &str) -> Result<Option<String>, AppError> {
    let rows = db.query(
        "SELECT d.book_id FROM reader_downloads d JOIN reader_books b ON b.id = d.book_id AND b.user_id = d.user_id \
         WHERE d.user_id = ?1 AND d.source = ?2 AND d.source_id = ?3 AND b.missing = 0",
        &[Value::text(uid), Value::text(source), Value::text(source_id)],
    )?;
    Ok(rows.first().map(|r| as_text(&r[0])))
}

/// `(source, source_id) → book_id` for every downloaded book still in the
/// library and visible.
pub fn downloaded_map(db: &Db, uid: &str) -> Result<HashMap<(String, String), String>, AppError> {
    let rows = db.query(
        "SELECT d.source, d.source_id, d.book_id FROM reader_downloads d JOIN reader_books b ON b.id = d.book_id AND b.user_id = d.user_id \
         WHERE d.user_id = ?1 AND b.missing = 0 AND b.hidden = 0",
        &[Value::text(uid)],
    )?;
    Ok(rows.iter().map(|r| ((as_text(&r[0]), as_text(&r[1])), as_text(&r[2]))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::test_db;

    #[test]
    fn catalogues_keep_passwords_sealed() {
        crypto::use_test_key();
        let db = test_db();
        let c = insert(&db, "u", "Home", "http://192.168.1.2:8080/opds", "ann", "pw", "").unwrap();
        assert_eq!(c.password, "pw");
        let raw = db.query("SELECT password FROM reader_catalogs WHERE id = ?1", &[Value::text(&c.id)]).unwrap();
        assert!(as_text(&raw[0][0]).starts_with("enc:v1:"));
        assert!(insert(&db, "u", "Again", "http://192.168.1.2:8080/opds", "", "", "").is_err());
        let listed = list(&db, "u").unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].password, "");
        assert!(listed[0].has_password);
        assert!(listed[0].public_json().get("password").is_none());
        assert_eq!(resolve(&db, "u", "home").unwrap().id, c.id);
        assert_eq!(resolve(&db, "u", "192.168").unwrap().id, c.id);
        assert!(resolve(&db, "other", "home").is_err());
        let c2 = update(&db, "u", &c.id, Some("Calibre"), None, Some("new")).unwrap();
        assert_eq!((c2.title.as_str(), c2.password.as_str(), c2.username.as_str()), ("Calibre", "new", "ann"));
        assert!(remove(&db, "u", &c.id).unwrap());
        assert!(list(&db, "u").unwrap().is_empty());
    }

    #[test]
    fn downloads_map_to_visible_books() {
        let db = test_db();
        let meta = crate::book::Meta { title: "Dante".into(), ..Default::default() };
        let b = crate::store::upsert(
            &db,
            "u",
            &crate::store::Scanned { path: "/h/Books/d.epub", format: "epub", meta: &meta, chapters: 1, has_cover: false, size: 1, mtime: 1, error: "" },
            false,
        )
        .unwrap();
        record_download(&db, "u", "gutenberg", "1012", &b.id, "https://www.gutenberg.org/ebooks/1012.epub3.images").unwrap();
        record_download(&db, "u", "gutenberg", "1012", &b.id, "again").unwrap();
        assert_eq!(downloaded_book(&db, "u", "gutenberg", "1012").unwrap().as_deref(), Some(b.id.as_str()));
        assert_eq!(downloaded_map(&db, "u").unwrap().len(), 1);
        crate::store::set_missing(&db, "u", &b.id, true).unwrap();
        assert!(downloaded_book(&db, "u", "gutenberg", "1012").unwrap().is_none());
        assert!(downloaded_map(&db, "u").unwrap().is_empty());
    }
}
