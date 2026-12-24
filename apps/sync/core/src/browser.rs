//! The browser's bookmarks, history and logins: what of its database travels.
//!
//! The database (`~/.local/share/lite/browser/browser.db`) is the browser's; lite-sync
//! opens it for a moment when there is something to read or to put in. The two share it
//! by SQLite's own locks: every change is one short `BEGIN IMMEDIATE` transaction, and
//! who comes second waits (up to five seconds). lite-sync never makes the database: until
//! the browser was opened once, what came for it waits in lite-sync's own files.
//!
//! The browser deletes rows without a word about them. So a bookmark that the documents
//! have and the table has not was deleted, but only in the very database that had it: each
//! has a random name ([`META`] `db`), and in a new one, or one put back from a backup by
//! somebody who took the name away, nothing counts as deleted.
//!
//! Logins are never readable here. The browser seals them, while its vault is unlocked,
//! with a key that only the vaults of the group have, into the table [`TABLE`]; the
//! documents carry those rows as they are (see lite-browser-core's `share`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use lite_compat::db::{Db, Value};
use serde::{Deserialize, Serialize};

use crate::clock::{Clock, Stamp};
use crate::crypto::{hash, random};
use crate::doc::{Doc, DocId, Val, KEYS_MAX};
use crate::id::{Id, Short};
use crate::items::Docs;

pub const BOOKMARKS: &str = "bookmarks";
pub const HISTORY: &str = "history";
pub const PASSWORDS: &str = "passwords";
pub const ITEMS: [&str; 3] = [BOOKMARKS, HISTORY, PASSWORDS];

/// What the browser and lite-sync tell each other: rows of (item, key, value).
pub const TABLE: &str = "browser_sync";
/// `db`: the database's name. `cleared`: until when the history was cleared. `me`: this
/// computer's id, there while logins are shared.
pub const META: &str = "meta";
/// The vault's public key of each computer; `paper:` before that of a recovery code.
pub const PUB: &str = "pub";
/// `<key>.<computer>`: a key of the logins, sealed for one vault.
pub const WRAP: &str = "wrap";
/// The sealed logins.
pub const LOGIN: &str = "login";
/// Values of logins that gave way to another one, for lite-sync to keep.
pub const LOST: &str = "lost";
/// This vault's own secret, and what it saw last of each login; none of lite-sync's.
pub const VAULT: &str = "vault";
pub const BASE: &str = "base";

const MARKS: &str = "browser_bookmarks";
const VISITS: &str = "liteaura_history";
/// The one account of the browser's tables.
const USER: &str = "local";

/// The history that travels: this many days and visits.
pub const DAYS: u64 = 90;
const VISITS_MAX: usize = 10_000;
/// The most a document of visits takes, well within what is sealed at once.
const BYTES_MAX: usize = 400_000;
const URL_MAX: usize = 2000;
/// Bookmarks are in this many documents, so that a new one does not send all of them.
const SHARDS: u8 = 64;

/// Where lite-sync is with a database.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    /// The database that had everything the documents have, for each item.
    pub db: BTreeMap<String, String>,
    /// The last visit read.
    pub row: i64,
}

type Res<T> = Result<T, lite_compat::errors::AppError>;

fn text(v: Option<&Value>) -> &str {
    match v {
        Some(Value::Text(s)) => s,
        _ => "",
    }
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Makes [`TABLE`] and names the database. Both programs call it.
pub fn ensure(db: &Db) -> Res<()> {
    db.execute(&format!("CREATE TABLE IF NOT EXISTS {TABLE} (item TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (item, key))"), &[])?;
    db.execute(&format!("INSERT OR IGNORE INTO {TABLE} (item, key, value) VALUES ('{META}', 'db', ?1)"), &[Value::text(Short(random()).to_string())])?;
    Ok(())
}

pub fn get(db: &Db, item: &str, key: &str) -> Res<Option<String>> {
    let rows = db.query(&format!("SELECT value FROM {TABLE} WHERE item = ?1 AND key = ?2"), &[Value::text(item), Value::text(key)])?;
    Ok(rows.first().map(|r| text(r.first()).to_string()))
}

/// `None` takes the row away.
pub fn put(db: &Db, item: &str, key: &str, value: Option<&str>) -> Res<()> {
    match value {
        Some(v) => db.execute(&format!("INSERT INTO {TABLE} (item, key, value) VALUES (?1, ?2, ?3) ON CONFLICT (item, key) DO UPDATE SET value = excluded.value"), &[Value::text(item), Value::text(key), Value::text(v)]),
        None => db.execute(&format!("DELETE FROM {TABLE} WHERE item = ?1 AND key = ?2"), &[Value::text(item), Value::text(key)]),
    }
    .map(|_| ())
}

pub fn all(db: &Db, item: &str) -> Res<BTreeMap<String, String>> {
    let rows = db.query(&format!("SELECT key, value FROM {TABLE} WHERE item = ?1"), &[Value::text(item)])?;
    Ok(rows.iter().map(|r| (text(r.first()).to_string(), text(r.get(1)).to_string())).collect())
}

/// Everything `f` does, or nothing of it; nobody else writes meanwhile.
pub fn whole<T>(db: &Db, f: impl FnOnce() -> Res<T>) -> Res<T> {
    db.execute("BEGIN IMMEDIATE", &[])?;
    match f() {
        Ok(v) => db.execute("COMMIT", &[]).map(|_| v),
        Err(e) => {
            let _ = db.execute("ROLLBACK", &[]);
            Err(e)
        }
    }
}

/// The browser's database, when the browser has made it.
pub fn open(path: &Path) -> Option<Db> {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0) {
        return None;
    }
    let db = Db::open(&format!("sqlite://{}", path.display())).ok()?;
    let has = |t: &str| db.query("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", &[Value::text(t)]).is_ok_and(|r| !r.is_empty());
    (has(MARKS) && has(VISITS) && ensure(&db).is_ok()).then_some(db)
}

// ---------- what is what ----------

/// The name of a bookmark: of its address, so two computers that saved one page have one.
fn mark_key(url: &str) -> String {
    Short(hash("bookmark", &[url.as_bytes()])[..16].try_into().expect("sixteen")).to_string()
}

fn shard(key: &str) -> String {
    format!("{:02x}", u8::from_str_radix(key.get(..2).unwrap_or("0"), 16).unwrap_or(0) % SHARDS)
}

fn is_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://")) && url.len() <= URL_MAX && !url.contains(char::is_control)
}

/// `YYYY-MM-DD HH:MM:SS`
fn is_time(t: &str) -> bool {
    t.len() == 19 && t.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 => b == b'-',
        10 => b == b' ',
        13 | 16 => b == b':',
        _ => b.is_ascii_digit(),
    })
}

/// The document of a visit: the day, and which quarter of it.
fn quarter(at: &str) -> String {
    format!("{}.{}", &at[..10], at[11..13].parse::<u8>().unwrap_or(0).min(23) / 6)
}

fn is_quarter(name: &str) -> bool {
    name.len() == 12 && is_time(&format!("{} 00:00:00", &name.get(..10).unwrap_or(""))) && matches!(&name[10..], ".0" | ".1" | ".2" | ".3")
}

/// The time `days` before `now` (ms), as the table writes it.
fn time_of(ms: u64) -> String {
    // Howard Hinnant's days to a civil date.
    let (secs, z) = (ms / 1000 % 86_400, (ms / 86_400_000) as i64 + 719_468);
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn oldest(now: u64) -> String {
    time_of(now.saturating_sub(DAYS * 86_400_000))
}

fn mark(v: &Val) -> Option<(String, String, String)> {
    serde_json::from_str(v.as_text()?).ok().filter(|(u, t, at): &(String, String, String)| is_url(u) && t.len() <= 1000 && is_time(at))
}

fn visit(v: &Val) -> Option<(String, String, String, String)> {
    let good = |(u, mode, q, at): &(String, String, String, String)| is_url(u) && mode.len() <= 20 && q.len() <= 1000 && is_time(at);
    serde_json::from_str(v.as_text()?).ok().filter(good)
}

fn as_val<T: Serialize>(v: &T) -> Val {
    Val::Text(serde_json::to_string(v).unwrap_or_default())
}

pub fn is_doc(id: &DocId) -> bool {
    match id.item.as_str() {
        BOOKMARKS => is_hex(&id.name, 2) && u8::from_str_radix(&id.name, 16).is_ok_and(|n| n < SHARDS),
        HISTORY => id.name.is_empty() || is_quarter(&id.name),
        PASSWORDS => id.name == "keys" || is_hex(&id.name, 1),
        _ => false,
    }
}

/// See [`crate::items::wanted`].
pub fn wanted(id: &DocId, key: &str, val: Option<&Val>) -> bool {
    match (id.item.as_str(), id.name.as_str()) {
        (BOOKMARKS, name) => is_hex(key, 32) && shard(key) == name && val.is_none_or(|v| mark(v).is_some_and(|(u, ..)| mark_key(&u) == key)),
        (HISTORY, "") => key == "cleared" && val.and_then(Val::as_text).is_some_and(is_time),
        (HISTORY, name) => (1..=64).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && val.and_then(visit).is_some_and(|v| quarter(&v.3) == name),
        (PASSWORDS, "keys") => {
            let sealed = |v: &Val| v.as_text().is_some_and(|t| t.len() <= 400 && t.strip_prefix("paper:").unwrap_or(t).bytes().all(|b| b.is_ascii_hexdigit()));
            let named = match key.split_once('.') {
                Some((PUB, id)) => is_hex(id, 64),
                Some((WRAP, rest)) => rest.split_once('.').is_some_and(|(k, id)| is_hex(k, 28) && is_hex(id, 64)),
                _ => false,
            };
            named && val.is_none_or(sealed)
        }
        (PASSWORDS, name) => is_hex(key, 32) && key.starts_with(name) && val.is_none_or(|v| v.as_text().is_some_and(|t| t.split_once('.').is_some_and(|(k, ct)| is_hex(k, 28) && ct.bytes().all(|b| b.is_ascii_hexdigit())))),
        _ => false,
    }
}

// ---------- from the database ----------

struct Marks<'a> {
    clock: &'a mut Clock,
    now: u64,
    me: Id,
}

/// What of a table is new against documents that hold one record for each row.
fn compare(docs: &mut Docs, item: &str, rows: BTreeMap<(String, String), Val>, deletes: bool, m: &mut Marks) -> Vec<DocId> {
    let mut out = BTreeSet::new();
    if deletes {
        for (id, d) in docs.iter_mut().filter(|(id, _)| id.item == item) {
            let gone: Vec<String> = d.records.iter().filter(|(k, r)| r.val.is_some() && !rows.contains_key(&(id.name.clone(), (*k).clone()))).map(|(k, _)| k.clone()).collect();
            for k in gone {
                d.set(&k, None, m.clock.tick(m.now, m.me));
                out.insert(id.clone());
            }
        }
    }
    for ((name, k), v) in rows {
        let id = DocId::new(item, &name);
        if !wanted(&id, &k, Some(&v)) {
            continue;
        }
        let d = docs.entry(id.clone()).or_default();
        let known = d.records.get(&k);
        // In another database than the last one, what was deleted elsewhere stays so.
        if d.get(&k) == Some(&v) || (known.is_none() && d.records.len() >= KEYS_MAX) || (!deletes && known.is_some()) {
            continue;
        }
        d.set(&k, Some(v), m.clock.tick(m.now, m.me));
        out.insert(id);
    }
    out.into_iter().collect()
}

/// Finds what the browser changed since the last time.
pub fn scan(db: &Db, item: &str, docs: &mut Docs, clock: &mut Clock, now: u64, me: Id, mark: &mut Mark) -> Res<Vec<DocId>> {
    let mut m = Marks { clock, now, me };
    let name = get(db, META, "db")?.unwrap_or_default();
    let same = mark.db.get(item) == Some(&name);
    match item {
        BOOKMARKS => {
            let rows = db.query(&format!("SELECT url, title, created_at FROM {MARKS} WHERE traveler_id = ?1"), &[Value::text(USER)])?;
            let mut out = BTreeMap::new();
            for r in &rows {
                let (url, title, at) = (text(r.first()), text(r.get(1)), text(r.get(2)));
                let title: String = title.chars().filter(|c| !c.is_control()).take(250).collect();
                let k = mark_key(url);
                out.insert((shard(&k), k), as_val(&(url, title, at)));
            }
            Ok(compare(docs, item, out, same, &mut m))
        }
        PASSWORDS => {
            let mut out = BTreeMap::new();
            for (what, k, v) in all(db, PUB)?.into_iter().map(|(k, v)| (PUB, k, v)).chain(all(db, WRAP)?.into_iter().map(|(k, v)| (WRAP, k, v))) {
                out.insert(("keys".to_string(), format!("{what}.{k}")), Val::Text(v));
            }
            for (k, v) in all(db, LOGIN)? {
                out.insert((k.get(..1).unwrap_or("").to_string(), k), Val::Text(v));
            }
            Ok(compare(docs, item, out, same, &mut m))
        }
        _ => scan_visits(db, docs, &mut m, mark, same),
    }
}

fn scan_visits(db: &Db, docs: &mut Docs, m: &mut Marks, mark: &mut Mark, same: bool) -> Res<Vec<DocId>> {
    let mut out = BTreeSet::new();
    let clears = DocId::new(HISTORY, "");
    let cleared = get(db, META, "cleared")?.filter(|t| is_time(t)).unwrap_or_default();
    let known = docs.get(&clears).and_then(|d| d.get("cleared")).and_then(Val::as_text).unwrap_or_default().to_string();
    if cleared > known {
        docs.entry(clears.clone()).or_default().set("cleared", Some(Val::Text(cleared.clone())), m.clock.tick(m.now, m.me));
        out.insert(clears);
        out.extend(tidy(docs, m.now));
        // The rows are numbered from the start again.
        mark.row = 0;
    }
    let last = db.query(&format!("SELECT max(rowid) FROM {VISITS}"), &[])?;
    let last = match last.first().and_then(|r| r.first()) {
        Some(Value::Int(n)) => *n,
        _ => 0,
    };
    if !same || last < mark.row {
        mark.row = 0;
    }
    if last == mark.row {
        return Ok(out.into_iter().collect());
    }
    let from = oldest(m.now).max(cleared).max(known);
    let sql = format!("SELECT id, url, mode, query, created_at FROM {VISITS} WHERE rowid > ?1 AND created_at > ?2 AND traveler_id = ?3 ORDER BY created_at DESC LIMIT {VISITS_MAX}");
    for r in db.query(&sql, &[Value::Int(mark.row), Value::text(from), Value::text(USER)])? {
        let at = text(r.get(4));
        if !is_time(at) {
            continue;
        }
        let (id, k) = (DocId::new(HISTORY, &quarter(at)), text(r.first()));
        let q: String = text(r.get(3)).chars().filter(|c| !c.is_control()).take(250).collect();
        let v = as_val(&(text(r.get(1)), text(r.get(2)), q, at));
        if !wanted(&id, k, Some(&v)) || docs.get(&id).is_some_and(|d| d.records.contains_key(k)) {
            continue;
        }
        docs.entry(id.clone()).or_default().set(k, Some(v), Stamp { at: m.now, count: 0, by: m.me });
        out.insert(id);
    }
    mark.row = last;
    out.extend(tidy(docs, m.now));
    Ok(out.into_iter().collect())
}

/// Keeps the visits within their bounds, the same way on every computer: what was cleared
/// goes, then what is too old, then the oldest of what is too much. Returns the documents
/// that changed or went.
pub fn tidy(docs: &mut Docs, now: u64) -> Vec<DocId> {
    let cleared = docs.get(&DocId::new(HISTORY, "")).and_then(|d| d.get("cleared")).and_then(Val::as_text).unwrap_or_default().to_string();
    let (first, mut out) = (oldest(now), Vec::new());
    let ids: Vec<DocId> = docs.keys().filter(|id| id.item == HISTORY && !id.name.is_empty()).cloned().collect();
    let mut left = VISITS_MAX;
    for id in ids.into_iter().rev() {
        let Some(d) = docs.get_mut(&id) else { continue };
        if left == 0 || id.name[..10] < first[..10] {
            docs.remove(&id);
            out.push(id);
            continue;
        }
        let had = d.records.len();
        let at = |r: &crate::doc::Record| r.val.as_ref().and_then(visit).map(|v| v.3).unwrap_or_default();
        if id.name[..10] <= *cleared.get(..10).unwrap_or("") {
            d.records.retain(|_, r| at(r) > cleared);
        }
        let size = |d: &Doc| d.records.iter().map(|(k, r)| k.len() + 60 + r.val.as_ref().and_then(Val::as_text).map_or(0, str::len)).sum::<usize>();
        if d.records.len() > KEYS_MAX.min(left) || size(d) > BYTES_MAX {
            let mut by_time: Vec<(String, String)> = d.records.iter().map(|(k, r)| (at(r), k.clone())).collect();
            by_time.sort();
            for (_, k) in by_time {
                if d.records.len() <= KEYS_MAX.min(left) && size(d) <= BYTES_MAX {
                    break;
                }
                d.records.remove(&k);
            }
        }
        left -= d.records.len();
        if d.records.len() != had {
            if d.records.is_empty() {
                docs.remove(&id);
            }
            out.push(id);
        }
    }
    out
}

/// A document of visits that nobody has a use for any more, or not yet.
pub fn is_past(id: &DocId, now: u64) -> bool {
    id.item == HISTORY && !id.name.is_empty() && id.name[..10] < oldest(now)[..10]
}

// ---------- into the database ----------

/// Brings the database to what the documents say; of the history only `touched`. True
/// when something was written.
pub fn apply(db: &Db, item: &str, docs: &Docs, touched: &BTreeSet<DocId>, mark: &mut Mark) -> Res<bool> {
    let name = get(db, META, "db")?.unwrap_or_default();
    let fresh = mark.db.get(item) != Some(&name);
    let changed = whole(db, || match item {
        BOOKMARKS => apply_marks(db, docs),
        PASSWORDS => apply_logins(db, docs),
        _ => apply_visits(db, docs, |id| fresh || touched.contains(id)),
    })?;
    mark.db.insert(item.into(), name);
    Ok(changed)
}

fn apply_marks(db: &Db, docs: &Docs) -> Res<bool> {
    let mut have: BTreeMap<String, (String, String, String)> = BTreeMap::new();
    for r in db.query(&format!("SELECT id, url, title FROM {MARKS} WHERE traveler_id = ?1"), &[Value::text(USER)])? {
        have.insert(mark_key(text(r.get(1))), (text(r.first()).into(), text(r.get(1)).into(), text(r.get(2)).into()));
    }
    let mut changed = false;
    for (k, r) in docs.iter().filter(|(id, _)| id.item == BOOKMARKS).flat_map(|(_, d)| &d.records) {
        match (r.val.as_ref().and_then(mark), have.get(k)) {
            (None, Some((_, url, _))) => {
                db.execute(&format!("DELETE FROM {MARKS} WHERE url = ?1 AND traveler_id = ?2"), &[Value::text(url.clone()), Value::text(USER)])?;
            }
            (Some((url, title, at)), None) => {
                let title = if title.is_empty() { Value::Null } else { Value::text(title) };
                db.execute(&format!("INSERT INTO {MARKS} (id, traveler_id, url, title, created_at) VALUES (?1, ?2, ?3, ?4, ?5)"), &[Value::text(k.clone()), Value::text(USER), Value::text(url), title, Value::text(at)])?;
            }
            (Some((_, title, _)), Some((id, _, was))) if title != was.chars().filter(|c| !c.is_control()).take(250).collect::<String>() => {
                db.execute(&format!("UPDATE {MARKS} SET title = ?1 WHERE id = ?2"), &[Value::text(title), Value::text(id.clone())])?;
            }
            _ => continue,
        }
        changed = true;
    }
    Ok(changed)
}

fn apply_logins(db: &Db, docs: &Docs) -> Res<bool> {
    let mut changed = false;
    let have = [(PUB, all(db, PUB)?), (WRAP, all(db, WRAP)?), (LOGIN, all(db, LOGIN)?)];
    for (id, d) in docs.iter().filter(|(id, _)| id.item == PASSWORDS) {
        for (k, r) in &d.records {
            let (item, k) = if id.name == "keys" { k.split_once('.').unwrap_or(("", "")) } else { (LOGIN, k.as_str()) };
            let Some((item, rows)) = have.iter().find(|(i, _)| *i == item) else { continue };
            let want = r.val.as_ref().and_then(Val::as_text);
            if rows.get(k).map(String::as_str) != want {
                put(db, item, k, want)?;
                changed = true;
            }
        }
    }
    Ok(changed)
}

fn apply_visits(db: &Db, docs: &Docs, wants: impl Fn(&DocId) -> bool) -> Res<bool> {
    let mut changed = false;
    let cleared = docs.get(&DocId::new(HISTORY, "")).and_then(|d| d.get("cleared")).and_then(Val::as_text).unwrap_or_default();
    if cleared > get(db, META, "cleared")?.unwrap_or_default().as_str() {
        db.execute(&format!("DELETE FROM {VISITS} WHERE created_at <= ?1 AND traveler_id = ?2"), &[Value::text(cleared), Value::text(USER)])?;
        put(db, META, "cleared", Some(cleared))?;
        changed = true;
    }
    for (_, d) in docs.iter().filter(|(id, _)| id.item == HISTORY && !id.name.is_empty() && wants(id)) {
        for (k, r) in &d.records {
            let Some((url, mode, query, at)) = r.val.as_ref().and_then(visit) else { continue };
            let query = if query.is_empty() { Value::Null } else { Value::text(query) };
            let sql = format!("INSERT OR IGNORE INTO {VISITS} (id, traveler_id, url, mode, query, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)");
            changed |= db.execute(&sql, &[Value::text(k.clone()), Value::text(USER), Value::text(url), Value::text(mode), query, Value::text(at)])? > 0;
        }
    }
    Ok(changed)
}

/// Tells the browser whether logins are shared, and as which computer.
pub fn share_logins(db: &Db, me: Option<&Id>) -> Res<()> {
    let me = me.map(Id::to_string);
    if get(db, META, "me")? != me {
        put(db, META, "me", me.as_deref())?;
    }
    Ok(())
}

/// The logins' values that gave way inside the vault, once.
pub fn take_lost(db: &Db) -> Res<BTreeMap<String, String>> {
    let lost = all(db, LOST)?;
    if !lost.is_empty() {
        db.execute(&format!("DELETE FROM {TABLE} WHERE item = ?1"), &[Value::text(LOST)])?;
    }
    Ok(lost)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const NOW: u64 = 1_900_000_000_000;

    /// The tables as the browser makes them.
    pub fn made(path: &Path) -> Db {
        let db = Db::open(&format!("sqlite://{}", path.display())).unwrap();
        db.execute(&format!("CREATE TABLE IF NOT EXISTS {MARKS} (id TEXT PRIMARY KEY, traveler_id TEXT NOT NULL, url TEXT NOT NULL, title TEXT, created_at TEXT NOT NULL DEFAULT (datetime('now')))"), &[]).unwrap();
        db.execute(&format!("CREATE TABLE IF NOT EXISTS {VISITS} (id TEXT PRIMARY KEY, traveler_id TEXT NOT NULL, url TEXT NOT NULL, mode TEXT NOT NULL DEFAULT 'page', query TEXT, created_at TEXT NOT NULL DEFAULT (datetime('now')))"), &[]).unwrap();
        ensure(&db).unwrap();
        db
    }

    pub fn add_mark(db: &Db, url: &str, title: &str) {
        db.execute(&format!("INSERT INTO {MARKS} (id, traveler_id, url, title, created_at) VALUES (?1, 'local', ?2, ?3, '2030-03-17 10:00:00')"), &[Value::text(Short(random()).to_string()), Value::text(url), Value::text(title)]).unwrap();
    }

    pub fn add_visit(db: &Db, id: &str, url: &str, at: &str) {
        db.execute(&format!("INSERT INTO {VISITS} (id, traveler_id, url, created_at) VALUES (?1, 'local', ?2, ?3)"), &[Value::text(id), Value::text(url), Value::text(at)]).unwrap();
    }

    pub fn urls(db: &Db, table: &str) -> Vec<String> {
        db.query(&format!("SELECT url FROM {table} ORDER BY url"), &[]).unwrap().iter().map(|r| text(r.first()).to_string()).collect()
    }

    struct Pc {
        _dir: tempfile::TempDir,
        db: Db,
        docs: Docs,
        clock: Clock,
        mark: Mark,
        me: Id,
    }

    impl Pc {
        fn new(n: u8) -> Pc {
            let dir = tempfile::tempdir().unwrap();
            let db = made(&dir.path().join("b.db"));
            Pc { _dir: dir, db, docs: Docs::new(), clock: Clock::default(), mark: Mark::default(), me: Id([n; 32]) }
        }
        fn scan(&mut self, item: &str, now: u64) -> usize {
            scan(&self.db, item, &mut self.docs, &mut self.clock, now, self.me, &mut self.mark).unwrap().len()
        }
        fn take(&mut self, item: &str, from: &Docs, now: u64) {
            let mut touched = BTreeSet::new();
            for (id, d) in from.iter().filter(|(id, _)| id.item == item) {
                assert!(is_doc(id));
                d.check(now).unwrap();
                self.docs.entry(id.clone()).or_default().merge(d, &mut self.clock, |k, v| wanted(id, k, v));
                touched.insert(id.clone());
            }
            tidy(&mut self.docs, now);
            apply(&self.db, item, &self.docs, &touched, &mut self.mark).unwrap();
        }
    }

    #[test]
    fn dates() {
        assert_eq!((time_of(0).as_str(), time_of(951_782_400_000).as_str(), time_of(NOW).as_str()), ("1970-01-01 00:00:00", "2000-02-29 00:00:00", "2030-03-17 17:46:40"));
        assert_eq!(quarter("2030-03-17 17:46:40"), "2030-03-17.2");
        assert!(is_quarter("2030-03-17.3") && !is_quarter("2030-03-17.4") && !is_quarter("../../../etc") && !is_quarter("éééééé"));
    }

    #[test]
    fn bookmarks_merge_one_by_one_and_deletions_travel() {
        let (mut a, mut b) = (Pc::new(1), Pc::new(2));
        add_mark(&a.db, "https://a.example/", "A");
        add_mark(&a.db, "https://both.example/", "Both");
        add_mark(&a.db, "javascript:alert(1)", "No");
        add_mark(&b.db, "https://both.example/", "Both");
        add_mark(&b.db, "https://b.example/", "B");
        a.scan(BOOKMARKS, NOW);
        b.scan(BOOKMARKS, NOW + 1);
        let (da, db) = (a.docs.clone(), b.docs.clone());
        a.take(BOOKMARKS, &db, NOW + 2);
        b.take(BOOKMARKS, &da, NOW + 2);
        assert_eq!(urls(&b.db, MARKS), ["https://a.example/", "https://b.example/", "https://both.example/"]);
        assert_eq!(urls(&a.db, MARKS).len(), 4);
        assert_eq!((a.scan(BOOKMARKS, NOW + 3), b.scan(BOOKMARKS, NOW + 3)), (0, 0), "nothing bounces");
        a.db.execute(&format!("DELETE FROM {MARKS} WHERE url LIKE '%both%'"), &[]).unwrap();
        assert_eq!(a.scan(BOOKMARKS, NOW + 4), 1);
        let da = a.docs.clone();
        b.take(BOOKMARKS, &da, NOW + 5);
        assert_eq!(urls(&b.db, MARKS), ["https://a.example/", "https://b.example/"]);
    }

    #[test]
    fn a_new_or_missing_database_deletes_nothing() {
        let mut a = Pc::new(1);
        add_mark(&a.db, "https://a.example/", "A");
        add_mark(&a.db, "https://b.example/", "B");
        a.scan(BOOKMARKS, NOW);
        let docs = a.docs.clone();
        a.take(BOOKMARKS, &docs, NOW);
        // The browser's folder was thrown away: a new database, with one bookmark in it.
        let fresh = Pc::new(9);
        (a._dir, a.db) = (fresh._dir, fresh.db);
        add_mark(&a.db, "https://c.example/", "C");
        a.scan(BOOKMARKS, NOW + 1);
        assert!(a.docs.values().flat_map(|d| d.records.values()).all(|r| r.val.is_some()), "nothing was deleted");
        let docs = a.docs.clone();
        a.take(BOOKMARKS, &docs, NOW + 2);
        assert_eq!(urls(&a.db, MARKS).len(), 3);
        assert!(open(Path::new("/nonexistent/browser.db")).is_none());
    }

    #[test]
    fn history_sends_what_is_new_and_is_bounded() {
        let (mut a, mut b) = (Pc::new(1), Pc::new(2));
        add_visit(&a.db, "v1", "https://old.example/", "2029-01-01 10:00:00");
        add_visit(&a.db, "v2", "https://one.example/", "2030-03-16 10:00:00");
        add_visit(&a.db, "v3", "https://two.example/", "2030-03-17 10:00:00");
        a.scan(HISTORY, NOW);
        assert_eq!(a.docs.len(), 2, "ninety days, a document for each part of a day");
        let da = a.docs.clone();
        b.take(HISTORY, &da, NOW);
        assert_eq!(urls(&b.db, VISITS), ["https://one.example/", "https://two.example/"]);
        assert_eq!(b.scan(HISTORY, NOW), 0);
        // One more visit changes one document, and is read alone.
        add_visit(&a.db, "v4", "https://three.example/", "2030-03-17 11:00:00");
        assert_eq!(a.scan(HISTORY, NOW + 1), 1);
        assert_eq!(a.docs.iter().filter(|(id, d)| da.get(id) != Some(d)).count(), 1);
        // Three months later the old ones are gone from the documents, not from the browser.
        a.scan(HISTORY, NOW + DAYS * 86_400_000 + 86_400_000);
        tidy(&mut a.docs, NOW + (DAYS + 2) * 86_400_000);
        assert!(a.docs.is_empty() && urls(&a.db, VISITS).len() == 4);
        // Far too many: the latest are kept, whatever the order they come in.
        let mut many = Docs::new();
        for i in 0..1500 {
            let at = format!("2030-03-17 0{}:{:02}:{:02}", i / 3600, i / 60 % 60, i % 60);
            many.entry(DocId::new(HISTORY, &quarter(&at))).or_default().set(&format!("x{i}"), Some(as_val(&("https://x.example/", "page", "", at.as_str()))), Stamp { at: 1, count: 0, by: Id([1; 32]) });
        }
        tidy(&mut many, NOW);
        let d = &many[&DocId::new(HISTORY, "2030-03-17.0")];
        assert!(d.records.len() == KEYS_MAX && d.records.contains_key("x1499") && !d.records.contains_key("x499"));
    }

    #[test]
    fn a_cleared_history_is_cleared_everywhere() {
        let (mut a, mut b) = (Pc::new(1), Pc::new(2));
        add_visit(&a.db, "v1", "https://one.example/", "2030-03-17 10:00:00");
        a.scan(HISTORY, NOW);
        let da = a.docs.clone();
        b.take(HISTORY, &da, NOW);
        add_visit(&b.db, "w1", "https://b.example/", "2030-03-17 12:30:00");
        b.scan(HISTORY, NOW);
        // a clears at noon, then goes on; the numbers of the rows start again.
        a.db.execute(&format!("DELETE FROM {VISITS}"), &[]).unwrap();
        put(&a.db, META, "cleared", Some("2030-03-17 12:00:00")).unwrap();
        add_visit(&a.db, "v2", "https://after.example/", "2030-03-17 12:01:00");
        a.scan(HISTORY, NOW + 1);
        let (da, db) = (a.docs.clone(), b.docs.clone());
        b.take(HISTORY, &da, NOW + 2);
        a.take(HISTORY, &db, NOW + 2);
        for p in [&a, &b] {
            assert_eq!(urls(&p.db, VISITS), ["https://after.example/", "https://b.example/"]);
            assert!(!format!("{:?}", p.docs).contains("one.example"));
        }
        assert_eq!(a.docs, b.docs);
    }

    #[test]
    fn odd_records_are_not_wanted() {
        let k = mark_key("https://a.example/");
        let id = DocId::new(BOOKMARKS, &shard(&k));
        let v = |u: &str| as_val(&(u, "t", "2030-01-01 00:00:00"));
        assert!(wanted(&id, &k, Some(&v("https://a.example/"))) && wanted(&id, &k, None));
        for bad in ["https://b.example/", "javascript:alert(1)", "file:///etc/passwd"] {
            assert!(!wanted(&id, &k, Some(&v(bad))), "{bad}");
        }
        let h = DocId::new(HISTORY, "2030-03-17.2");
        let v = |at: &str| as_val(&("https://a.example/", "page", "", at));
        assert!(wanted(&h, "v1", Some(&v("2030-03-17 17:00:00"))) && !wanted(&h, "v1", Some(&v("2030-03-18 17:00:00"))) && !wanted(&h, "v'1", Some(&v("2030-03-17 17:00:00"))));
        let p = DocId::new(PASSWORDS, "keys");
        assert!(wanted(&p, &format!("pub.{}", "a".repeat(64)), Some(&Val::text("paper:00ff"))) && !wanted(&p, "sec", Some(&Val::text("00"))) && !wanted(&p, "me", None));
        assert!(!is_doc(&DocId::new(PASSWORDS, "vault")) && !is_doc(&DocId::new(BOOKMARKS, "40")) && !is_doc(&DocId::new("cookies", "")));
    }
}
