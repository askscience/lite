//! Database access for contacts, groups, settings and CardDAV bookkeeping.
//! Everything goes through the SDK's synchronous `Db` (one connection on the
//! plugin's runtime thread), so routes and tools share these functions.

use serde_json::Value as Json;
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_opt_text, as_text};

use crate::model::{clean_groups, Contact};
use crate::text::{fold, tokens};

const COLS: &str = "id, uid, prefix, given_name, middle_name, family_name, suffix, nickname, \
    company, department, title, birthday, notes, favorite, emails, phones, addresses, urls, \
    groups_json, photo_rev, (photo IS NOT NULL), account_id, created_at, updated_at";

fn parse_list<T: serde::de::DeserializeOwned>(v: &Value) -> Vec<T> {
    serde_json::from_str(&as_text(v)).unwrap_or_default()
}

fn row_contact(r: &[Value]) -> Contact {
    Contact {
        id: as_text(&r[0]),
        uid: as_text(&r[1]),
        prefix: as_text(&r[2]),
        given_name: as_text(&r[3]),
        middle_name: as_text(&r[4]),
        family_name: as_text(&r[5]),
        suffix: as_text(&r[6]),
        nickname: as_text(&r[7]),
        company: as_text(&r[8]),
        department: as_text(&r[9]),
        title: as_text(&r[10]),
        birthday: as_text(&r[11]),
        notes: as_text(&r[12]),
        favorite: as_int(&r[13]) != 0,
        emails: parse_list(&r[14]),
        phones: parse_list(&r[15]),
        addresses: parse_list(&r[16]),
        urls: parse_list(&r[17]),
        groups: parse_list(&r[18]),
        photo_rev: as_int(&r[19]),
        has_photo: as_int(&r[20]) != 0,
        account_id: as_opt_text(&r[21]).filter(|s| !s.is_empty()),
        created_at: as_text(&r[22]),
        updated_at: as_text(&r[23]),
    }
}

fn to_json_text<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

/// Every contact of a user, in family-name order.
pub fn list(db: &Db, user: &str) -> Result<Vec<Contact>, AppError> {
    let rows = db.query(
        &format!("SELECT {COLS} FROM contacts_contacts WHERE user_id = ?1 ORDER BY sort_family, sort_given"),
        &[Value::text(user)],
    )?;
    Ok(rows.iter().map(|r| row_contact(r)).collect())
}

pub fn get(db: &Db, user: &str, id: &str) -> Result<Option<Contact>, AppError> {
    let rows = db.query(
        &format!("SELECT {COLS} FROM contacts_contacts WHERE user_id = ?1 AND id = ?2"),
        &[Value::text(user), Value::text(id)],
    )?;
    Ok(rows.first().map(|r| row_contact(r)))
}

pub fn require(db: &Db, user: &str, id: &str) -> Result<Contact, AppError> {
    get(db, user, id)?.ok_or_else(|| AppError::NotFound("Contact not found".into()))
}

pub fn find_by_uid(db: &Db, user: &str, uid: &str) -> Result<Option<Contact>, AppError> {
    if uid.is_empty() { return Ok(None); }
    let rows = db.query(
        &format!("SELECT {COLS} FROM contacts_contacts WHERE user_id = ?1 AND uid = ?2 LIMIT 1"),
        &[Value::text(user), Value::text(uid)],
    )?;
    Ok(rows.first().map(|r| row_contact(r)))
}

/// Insert a new contact; fills `id`, `uid` (when empty) and the timestamps.
/// Tells the desktop search.
pub fn insert(db: &Db, user: &str, c: &mut Contact) -> Result<(), AppError> {
    insert_quiet(db, user, c)?;
    crate::search::changed(user, c);
    Ok(())
}

/// [`insert`] without telling the desktop search: for bulk writers that send
/// one batch at the end (`crate::search::changed_many`).
pub fn insert_quiet(db: &Db, user: &str, c: &mut Contact) -> Result<(), AppError> {
    if c.id.is_empty() { c.id = uuid::Uuid::new_v4().to_string(); }
    if c.uid.is_empty() { c.uid = format!("urn:uuid:{}", uuid::Uuid::new_v4()); }
    let (sf, sg) = c.sort_keys();
    // A contact created inside a CardDAV account is uploaded on the next sync.
    let dirty = c.account_id.is_some() as i64;
    db.execute(
        "INSERT INTO contacts_contacts (id, user_id, uid, prefix, given_name, middle_name, family_name, \
         suffix, nickname, display_name, company, department, title, birthday, notes, favorite, emails, \
         phones, addresses, urls, groups_json, search_text, sort_family, sort_given, account_id, dirty, \
         created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, \
         ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, datetime('now'), datetime('now'))",
        &[
            Value::text(&c.id), Value::text(user), Value::text(&c.uid), Value::text(&c.prefix),
            Value::text(&c.given_name), Value::text(&c.middle_name), Value::text(&c.family_name),
            Value::text(&c.suffix), Value::text(&c.nickname), Value::text(c.display_name()),
            Value::text(&c.company), Value::text(&c.department), Value::text(&c.title),
            Value::text(&c.birthday), Value::text(&c.notes), Value::Int(c.favorite as i64),
            Value::text(to_json_text(&c.emails)), Value::text(to_json_text(&c.phones)),
            Value::text(to_json_text(&c.addresses)), Value::text(to_json_text(&c.urls)),
            Value::text(to_json_text(&c.groups)), Value::text(c.search_text()), Value::text(sf),
            Value::text(sg), c.account_id.as_deref().map(Value::text).unwrap_or(Value::Null),
            Value::Int(dirty),
        ],
    )?;
    if let Some(stored) = get(db, user, &c.id)? {
        c.created_at = stored.created_at;
        c.updated_at = stored.updated_at;
    }
    Ok(())
}

/// Save a contact's fields. `mark_dirty`: the change is the user's (it must
/// reach the CardDAV server), not one the sync itself wrote. Tells the
/// desktop search.
pub fn update(db: &Db, user: &str, c: &Contact, mark_dirty: bool) -> Result<(), AppError> {
    update_quiet(db, user, c, mark_dirty)?;
    if let Some(stored) = get(db, user, &c.id)? {
        crate::search::changed(user, &stored);
    }
    Ok(())
}

/// [`update`] without telling the desktop search (bulk writers batch it).
pub fn update_quiet(db: &Db, user: &str, c: &Contact, mark_dirty: bool) -> Result<(), AppError> {
    let (sf, sg) = c.sort_keys();
    let changed = db.execute(
        "UPDATE contacts_contacts SET uid = ?1, prefix = ?2, given_name = ?3, middle_name = ?4, \
         family_name = ?5, suffix = ?6, nickname = ?7, display_name = ?8, company = ?9, department = ?10, \
         title = ?11, birthday = ?12, notes = ?13, favorite = ?14, emails = ?15, phones = ?16, \
         addresses = ?17, urls = ?18, groups_json = ?19, search_text = ?20, sort_family = ?21, \
         sort_given = ?22, dirty = CASE WHEN ?23 = 1 AND account_id IS NOT NULL THEN 1 ELSE dirty END, \
         updated_at = datetime('now') WHERE id = ?24 AND user_id = ?25",
        &[
            Value::text(&c.uid), Value::text(&c.prefix), Value::text(&c.given_name),
            Value::text(&c.middle_name), Value::text(&c.family_name), Value::text(&c.suffix),
            Value::text(&c.nickname), Value::text(c.display_name()), Value::text(&c.company),
            Value::text(&c.department), Value::text(&c.title), Value::text(&c.birthday),
            Value::text(&c.notes), Value::Int(c.favorite as i64),
            Value::text(to_json_text(&c.emails)), Value::text(to_json_text(&c.phones)),
            Value::text(to_json_text(&c.addresses)), Value::text(to_json_text(&c.urls)),
            Value::text(to_json_text(&c.groups)), Value::text(c.search_text()), Value::text(sf),
            Value::text(sg), Value::Int(mark_dirty as i64), Value::text(&c.id), Value::text(user),
        ],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound("Contact not found".into()));
    }
    Ok(())
}

/// Move a contact into a CardDAV account (or back to this device: `None`).
pub fn set_account(db: &Db, user: &str, id: &str, account: Option<&str>) -> Result<(), AppError> {
    let cur = db.query(
        "SELECT account_id, remote_href, remote_etag FROM contacts_contacts WHERE id = ?1 AND user_id = ?2",
        &[Value::text(id), Value::text(user)],
    )?;
    let Some(row) = cur.first() else { return Err(AppError::NotFound("Contact not found".into())) };
    let old = as_opt_text(&row[0]).filter(|s| !s.is_empty());
    if old.as_deref() == account { return Ok(()); }
    if let (Some(old), Some(href)) = (old, as_opt_text(&row[1]).filter(|s| !s.is_empty())) {
        add_tombstone(db, user, &old, &href, &as_text(&row[2]))?;
    }
    db.execute(
        "UPDATE contacts_contacts SET account_id = ?1, remote_href = NULL, remote_etag = NULL, \
         dirty = ?2 WHERE id = ?3 AND user_id = ?4",
        &[account.map(Value::text).unwrap_or(Value::Null), Value::Int(account.is_some() as i64),
          Value::text(id), Value::text(user)],
    )?;
    Ok(())
}

fn add_tombstone(db: &Db, user: &str, account: &str, href: &str, etag: &str) -> Result<(), AppError> {
    db.execute(
        "INSERT OR REPLACE INTO contacts_tombstones (account_id, user_id, href, etag) VALUES (?1, ?2, ?3, ?4)",
        &[Value::text(account), Value::text(user), Value::text(href), Value::text(etag)],
    )?;
    Ok(())
}

/// Delete a contact. One that lives on a CardDAV server leaves a tombstone so
/// the next sync deletes it there too. Tells the desktop search.
pub fn delete(db: &Db, user: &str, id: &str) -> Result<bool, AppError> {
    let gone = delete_quiet(db, user, id)?;
    if gone {
        crate::search::gone(user, vec![id.to_string()]);
    }
    Ok(gone)
}

/// [`delete`] without telling the desktop search (bulk writers batch it).
pub fn delete_quiet(db: &Db, user: &str, id: &str) -> Result<bool, AppError> {
    let cur = db.query(
        "SELECT account_id, remote_href, remote_etag FROM contacts_contacts WHERE id = ?1 AND user_id = ?2",
        &[Value::text(id), Value::text(user)],
    )?;
    let Some(row) = cur.first() else { return Ok(false) };
    if let (Some(acc), Some(href)) = (as_opt_text(&row[0]).filter(|s| !s.is_empty()), as_opt_text(&row[1]).filter(|s| !s.is_empty())) {
        add_tombstone(db, user, &acc, &href, &as_text(&row[2]))?;
    }
    let n = db.execute("DELETE FROM contacts_contacts WHERE id = ?1 AND user_id = ?2", &[Value::text(id), Value::text(user)])?;
    Ok(n > 0)
}

pub fn set_photo(db: &Db, user: &str, id: &str, photo: Option<Vec<u8>>) -> Result<(), AppError> {
    let n = db.execute(
        "UPDATE contacts_contacts SET photo = ?1, photo_rev = photo_rev + 1, \
         dirty = CASE WHEN account_id IS NOT NULL THEN 1 ELSE dirty END, updated_at = datetime('now') \
         WHERE id = ?2 AND user_id = ?3",
        &[photo.map(Value::blob).unwrap_or(Value::Null), Value::text(id), Value::text(user)],
    )?;
    if n == 0 { return Err(AppError::NotFound("Contact not found".into())); }
    Ok(())
}

/// Store a photo written by a sync or import (no dirty mark).
pub fn set_photo_quiet(db: &Db, user: &str, id: &str, photo: Option<Vec<u8>>) -> Result<(), AppError> {
    db.execute(
        "UPDATE contacts_contacts SET photo = ?1, photo_rev = photo_rev + 1 WHERE id = ?2 AND user_id = ?3",
        &[photo.map(Value::blob).unwrap_or(Value::Null), Value::text(id), Value::text(user)],
    )?;
    Ok(())
}

pub fn get_photo(db: &Db, user: &str, id: &str) -> Result<Option<Vec<u8>>, AppError> {
    let rows = db.query(
        "SELECT photo FROM contacts_contacts WHERE id = ?1 AND user_id = ?2",
        &[Value::text(id), Value::text(user)],
    )?;
    Ok(rows.first().and_then(|r| match &r[0] {
        Value::Blob(b) if !b.is_empty() => Some(b.clone()),
        _ => None,
    }))
}

/* ── Search ───────────────────────────────────────────────────── */

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// Contacts matching every word of `q` (accent- and case-insensitive),
/// best matches first: a name that starts with the query, then a name word,
/// an email, anything else; favourites break ties.
pub fn search(db: &Db, user: &str, q: &str, limit: usize) -> Result<Vec<Contact>, AppError> {
    let toks = tokens(q);
    if toks.is_empty() {
        let mut all = list(db, user)?;
        all.sort_by_key(|c| !c.favorite);
        all.truncate(limit);
        return Ok(all);
    }
    let mut sql = format!("SELECT {COLS} FROM contacts_contacts WHERE user_id = ?1");
    let mut params = vec![Value::text(user)];
    for t in &toks {
        params.push(Value::text(format!("%{}%", like_escape(t))));
        sql.push_str(&format!(" AND search_text LIKE ?{} ESCAPE '\\'", params.len()));
    }
    sql.push_str(" LIMIT 2000");
    let rows = db.query(&sql, &params)?;
    let qf = fold(q.trim());
    let mut scored: Vec<(u8, Contact)> = rows.iter().map(|r| {
        let c = row_contact(r);
        let name = fold(&c.display_name());
        let score = if name.starts_with(&qf) || fold(&c.nickname).starts_with(&qf) {
            0
        } else if name.split_whitespace().any(|w| toks.iter().any(|t| w.starts_with(t.as_str()))) {
            1
        } else if c.emails.iter().any(|e| fold(&e.value).starts_with(toks[0].as_str())) {
            2
        } else {
            3
        };
        (score * 2 + (!c.favorite) as u8, c)
    }).collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.sort_keys().0.cmp(&b.1.sort_keys().0)));
    Ok(scored.into_iter().take(limit).map(|(_, c)| c).collect())
}

/// Resolve what a tool was given (a contact id, or a name) to one contact.
/// A name must match exactly one contact, or the most likely one when the
/// display name is an exact (folded) match.
pub fn resolve(db: &Db, user: &str, id_or_name: &str) -> Result<Contact, AppError> {
    let v = id_or_name.trim();
    if v.is_empty() {
        return Err(AppError::BadRequest("contact_id required".into()));
    }
    if let Some(c) = get(db, user, v)? { return Ok(c); }
    let found = search(db, user, v, 20)?;
    let exact: Vec<&Contact> = found.iter().filter(|c| fold(&c.display_name()) == fold(v)).collect();
    if exact.len() == 1 { return Ok(exact[0].clone()); }
    match found.len() {
        0 => Err(AppError::NotFound(format!("No contact matches \"{v}\""))),
        1 => Ok(found[0].clone()),
        n => Err(AppError::BadRequest(format!(
            "{n} contacts match \"{v}\": {}. Pass the contact_id.",
            found.iter().take(6).map(|c| format!("{} ({})", c.display_name(), c.id)).collect::<Vec<_>>().join(", ")
        ))),
    }
}

/* ── Groups ───────────────────────────────────────────────────── */

/// Groups in use, with their member counts, alphabetically.
pub fn groups(db: &Db, user: &str) -> Result<Vec<(String, usize)>, AppError> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for c in list(db, user)? {
        for g in c.groups {
            match out.iter_mut().find(|(n, _)| fold(n) == fold(&g)) {
                Some(slot) => slot.1 += 1,
                None => out.push((g, 1)),
            }
        }
    }
    out.sort_by_key(|(n, _)| fold(n));
    Ok(out)
}

/// Rename a group (`to` empty = remove it from everyone). Returns the
/// number of contacts changed.
pub fn rename_group(db: &Db, user: &str, from: &str, to: &str) -> Result<usize, AppError> {
    let from_f = fold(from.trim());
    let mut done = Vec::new();
    for mut c in list(db, user)? {
        if !c.groups.iter().any(|g| fold(g) == from_f) { continue; }
        let mut next: Vec<String> = c.groups.iter().filter(|g| fold(g) != from_f).cloned().collect();
        if !to.trim().is_empty() { next.push(to.trim().to_string()); }
        c.groups = clean_groups(next);
        update_quiet(db, user, &c, true)?;
        done.extend(get(db, user, &c.id)?);
    }
    crate::search::changed_many(user, &done);
    Ok(done.len())
}

/// Add (or remove) a group on several contacts.
pub fn assign_group(db: &Db, user: &str, ids: &[String], group: &str, add: bool) -> Result<usize, AppError> {
    let gf = fold(group.trim());
    if gf.is_empty() { return Err(AppError::BadRequest("group required".into())); }
    let mut done = Vec::new();
    for id in ids {
        let Some(mut c) = get(db, user, id)? else { continue };
        let has = c.groups.iter().any(|g| fold(g) == gf);
        if add == has { continue; }
        if add { c.groups.push(group.trim().to_string()); } else { c.groups.retain(|g| fold(g) != gf); }
        c.groups = clean_groups(c.groups);
        update_quiet(db, user, &c, true)?;
        done.extend(get(db, user, &c.id)?);
    }
    crate::search::changed_many(user, &done);
    Ok(done.len())
}

/* ── Settings ─────────────────────────────────────────────────── */

#[derive(Debug, Clone)]
pub struct Settings {
    pub birthday_reminders: bool,
    pub sort_order: String,
}

pub fn settings(db: &Db, user: &str) -> Result<Settings, AppError> {
    let rows = db.query(
        "SELECT birthday_reminders, sort_order FROM contacts_settings WHERE user_id = ?1",
        &[Value::text(user)],
    )?;
    Ok(match rows.first() {
        Some(r) => Settings { birthday_reminders: as_int(&r[0]) != 0, sort_order: as_text(&r[1]) },
        None => Settings { birthday_reminders: true, sort_order: "family".into() },
    })
}

pub fn save_settings(db: &Db, user: &str, s: &Settings) -> Result<(), AppError> {
    let order = if s.sort_order == "given" { "given" } else { "family" };
    db.execute(
        "INSERT INTO contacts_settings (user_id, birthday_reminders, sort_order) VALUES (?1, ?2, ?3) \
         ON CONFLICT(user_id) DO UPDATE SET birthday_reminders = excluded.birthday_reminders, \
         sort_order = excluded.sort_order",
        &[Value::text(user), Value::Int(s.birthday_reminders as i64), Value::text(order)],
    )?;
    Ok(())
}

pub fn settings_json(s: &Settings) -> Json {
    serde_json::json!({ "birthday_reminders": s.birthday_reminders, "sort_order": s.sort_order })
}

/// Mark a contact's birthday as announced for `year`; returns false when it
/// already was (so two windows never announce the same birthday twice).
pub fn claim_birthday(db: &Db, user: &str, id: &str, year: &str) -> Result<bool, AppError> {
    let n = db.execute(
        "UPDATE contacts_contacts SET birthday_notified = ?1 WHERE id = ?2 AND user_id = ?3 AND birthday_notified != ?1",
        &[Value::text(year), Value::text(id), Value::text(user)],
    )?;
    Ok(n > 0)
}

/// Undo [`claim_birthday`] for `year` (the announcement reached nobody), so
/// the top bar's catch-up announces it at the next sign-in.
pub fn release_birthday(db: &Db, user: &str, id: &str, year: &str) -> Result<(), AppError> {
    db.execute(
        "UPDATE contacts_contacts SET birthday_notified = '' WHERE id = ?1 AND user_id = ?2 AND birthday_notified = ?3",
        &[Value::text(id), Value::text(user), Value::text(year)],
    )?;
    Ok(())
}

/// The accounts that have at least one birthday on file.
pub fn users_with_birthdays(db: &Db) -> Result<Vec<String>, AppError> {
    let rows = db.query("SELECT DISTINCT user_id FROM contacts_contacts WHERE birthday != ''", &[])?;
    Ok(rows.iter().map(|r| as_text(&r[0])).collect())
}

#[cfg(test)]
pub mod testdb {
    use super::*;

    /// A fresh database file with the plugin's migrations applied.
    pub fn open(name: &str) -> Db {
        let path = std::env::temp_dir().join(format!("contacts-test-{name}-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let db = Db::open(&format!("sqlite://{}", path.display())).unwrap();
        let sql = include_str!("../migrations/001_init.sql");
        let no_comments: String = sql.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
        for stmt in no_comments.split(';') {
            if !stmt.trim().is_empty() {
                db.execute(stmt, &[]).unwrap();
            }
        }
        db
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ContactInput, Labeled};

    fn add(db: &Db, given: &str, family: &str, email: &str) -> Contact {
        let mut c = Contact::default();
        c.apply(ContactInput {
            given_name: Some(given.into()),
            family_name: Some(family.into()),
            emails: Some(if email.is_empty() { vec![] } else { vec![Labeled { label: "home".into(), value: email.into() }] }),
            ..Default::default()
        }).unwrap();
        insert(db, "u1", &mut c).unwrap();
        c
    }

    #[test]
    fn crud_roundtrip_and_user_scoping() {
        let db = testdb::open("crud");
        let mut c = add(&db, "Mário", "Rossi", "mario@example.com");
        assert!(c.uid.starts_with("urn:uuid:"));
        let got = require(&db, "u1", &c.id).unwrap();
        assert_eq!(got.given_name, "Mário");
        assert!(get(&db, "u2", &c.id).unwrap().is_none());
        c.favorite = true;
        update(&db, "u1", &c, true).unwrap();
        assert!(require(&db, "u1", &c.id).unwrap().favorite);
        assert!(delete(&db, "u1", &c.id).unwrap());
        assert!(get(&db, "u1", &c.id).unwrap().is_none());
    }

    #[test]
    fn search_is_accent_insensitive_and_ranked() {
        let db = testdb::open("search");
        add(&db, "Marco", "Bianchi", "marco@example.com");
        add(&db, "Mário", "Rossi", "m.rossi@example.com");
        add(&db, "Anna", "Marconi", "anna@example.com");
        let r = search(&db, "u1", "mario", 10).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].family_name, "Rossi");
        let r = search(&db, "u1", "marc", 10).unwrap();
        assert_eq!(r[0].given_name, "Marco");
        assert_eq!(r.len(), 2);
        assert!(search(&db, "u2", "marco", 10).unwrap().is_empty());
        // `%` in a query is literal.
        assert!(search(&db, "u1", "%", 10).unwrap().is_empty());
    }

    #[test]
    fn resolve_by_name() {
        let db = testdb::open("resolve");
        let marco = add(&db, "Marco", "Bianchi", "");
        add(&db, "Marco", "Verdi", "");
        assert_eq!(resolve(&db, "u1", "marco bianchi").unwrap().id, marco.id);
        assert!(resolve(&db, "u1", "Marco").is_err());
        assert_eq!(resolve(&db, "u1", &marco.id).unwrap().id, marco.id);
    }

    #[test]
    fn groups_rename_and_assign() {
        let db = testdb::open("groups");
        let a = add(&db, "A", "One", "");
        let b = add(&db, "B", "Two", "");
        assert_eq!(assign_group(&db, "u1", &[a.id.clone(), b.id.clone()], "Family", true).unwrap(), 2);
        assert_eq!(groups(&db, "u1").unwrap(), vec![("Family".to_string(), 2)]);
        rename_group(&db, "u1", "family", "Relatives").unwrap();
        assert_eq!(groups(&db, "u1").unwrap(), vec![("Relatives".to_string(), 2)]);
        assign_group(&db, "u1", std::slice::from_ref(&a.id), "Relatives", false).unwrap();
        assert_eq!(groups(&db, "u1").unwrap(), vec![("Relatives".to_string(), 1)]);
        rename_group(&db, "u1", "Relatives", "").unwrap();
        assert!(groups(&db, "u1").unwrap().is_empty());
    }

    #[test]
    fn settings_default_and_save() {
        let db = testdb::open("settings");
        let s = settings(&db, "u1").unwrap();
        assert!(s.birthday_reminders);
        save_settings(&db, "u1", &Settings { birthday_reminders: false, sort_order: "given".into() }).unwrap();
        let s = settings(&db, "u1").unwrap();
        assert!(!s.birthday_reminders);
        assert_eq!(s.sort_order, "given");
    }

    #[test]
    fn deleting_a_synced_contact_leaves_a_tombstone() {
        let db = testdb::open("tomb");
        let mut c = add(&db, "A", "B", "");
        db.execute("UPDATE contacts_contacts SET account_id = 'acc', remote_href = '/ab/1.vcf', remote_etag = 'e1' WHERE id = ?1", &[Value::text(&c.id)]).unwrap();
        c = require(&db, "u1", &c.id).unwrap();
        assert!(delete(&db, "u1", &c.id).unwrap());
        let rows = db.query("SELECT href, etag FROM contacts_tombstones WHERE account_id = 'acc'", &[]).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(as_text(&rows[0][0]), "/ab/1.vcf");
    }
}
