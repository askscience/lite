//! Two copies of an app's rows made one: the computer's and a phone's, each changed on its
//! own while the two were apart. The same rules as for notes (lite_notes_core::sync), for
//! apps whose things are rows: tasks, events, contacts.
//!
//! The computer leads ([`Near`]) and the phone answers ([`Far`]), in JSON messages: `do`
//! from the computer, `is` from the phone. The computer keeps the rows as they were when the
//! two last agreed ([`Base`]): who differs from that is who changed. A round is `list` (what
//! the phone has, as hashes), `get` (what changed there), `put` (what is newer here, kept
//! only if the phone's is still the one listed), again until nothing is left to do.
//!
//! It may break off anywhere: the base only moves when both have the same row. A row changed
//! on both sides is merged column by column, the newer one wins the same column, and of two
//! long texts both are kept. What one deleted and the other changed is kept. Accounts and
//! passwords stay on the computer (kinds.rs).

mod any;
mod due;
mod kinds;

use std::collections::{BTreeMap, BTreeSet};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_text;
use serde_json::{json, Value as Json};

pub use any::{file, Answer, Book, Lead, APPS};
pub use due::due;
pub use kinds::{Kind, Table, KINDS};

const USER: &str = "local";
/// Bytes of rows in one message, about.
const LOAD: usize = 1024 * 1024;
const ASKED: usize = 500;
/// Rounds one after the other before waiting for the next change: a guard, never needed.
const ROUNDS: u32 = 12;

pub fn kind(app: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.app == app)
}

/// A row: its columns, and those that go along.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    v: Vec<Json>,
    quiet: Vec<Json>,
}

/// Table (by its place) and id.
type Key = (usize, String);

fn fnv(s: &str) -> String {
    // FNV-1a: it tells versions apart, nobody has to be kept from forging one.
    let h = s.bytes().fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128, |h, b| (h ^ u128::from(b)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b));
    format!("{h:032x}")
}

impl Row {
    fn hash(&self) -> String {
        fnv(&Json::from(self.v.clone()).to_string())
    }

    /// As the base keeps it: of a picture only the hash.
    fn short(&self, t: &Table) -> Vec<Json> {
        self.v.iter().zip(t.columns).map(|(v, c)| if t.blobs.contains(c) && !v.is_null() { fnv(&v.to_string()).into() } else { v.clone() }).collect()
    }

    fn at(&self, t: &Table) -> &str {
        t.quiet.iter().position(|c| *c == "updated_at").and_then(|i| self.quiet[i].as_str()).unwrap_or("")
    }

    fn pack(&self, k: &Key) -> Json {
        json!({"t": k.0, "id": k.1, "v": self.v, "q": self.quiet})
    }

    fn unpack(kind: &Kind, m: &Json) -> Option<(Key, Row)> {
        let t = usize::try_from(m["t"].as_u64()?).ok()?;
        let id = m["id"].as_str().filter(|i| good_id(i))?;
        let of = |v: &Json, n: usize| v.as_array().filter(|a| a.len() == n && a.iter().all(|x| x.is_string() || x.is_i64() || x.is_null())).cloned();
        let table = kind.tables.get(t)?;
        let row = Row { v: of(&m["v"], table.columns.len())?, quiet: of(&m["q"], table.quiet.len())? };
        let blobs = row.v.iter().zip(table.columns).filter(|(_, c)| table.blobs.contains(c));
        blobs.clone().all(|(v, _)| v.as_str().is_none_or(|s| B64.decode(s).is_ok())).then_some(((t, id.to_string()), row))
    }
}

fn good_id(i: &str) -> bool {
    (1..=128).contains(&i.len()) && i.bytes().all(|b| b.is_ascii_graphic())
}

fn json_of(v: &Value) -> Json {
    match v {
        Value::Null => Json::Null,
        Value::Int(n) => (*n).into(),
        Value::Text(s) => s.clone().into(),
        Value::Blob(b) => B64.encode(b).into(),
    }
}

fn value_of(v: &Json, blob: bool) -> Value {
    match v {
        Json::String(s) if blob => B64.decode(s).map_or(Value::Null, Value::Blob),
        Json::String(s) => Value::text(s.as_str()),
        Json::Number(n) => Value::Int(n.as_i64().unwrap_or(0)),
        _ => Value::Null,
    }
}

fn read(db: &Db, kind: &Kind, only: Option<&Key>, far: bool) -> Result<BTreeMap<Key, Row>, AppError> {
    let mut all = BTreeMap::new();
    for (i, t) in kind.tables.iter().enumerate().filter(|(i, _)| only.is_none_or(|k| k.0 == *i)) {
        let mut sql = format!("SELECT id, {} FROM {} WHERE user_id = ?1", [t.columns, t.quiet].concat().join(", "), t.name);
        let mut p = vec![Value::text(USER)];
        if far {
            sql += &format!(" AND {}", t.offered);
        }
        if let Some(k) = only {
            sql += " AND id = ?2";
            p.push(Value::text(k.1.as_str()));
        }
        for r in db.query(&sql, &p)? {
            let (v, quiet) = r[1..].split_at(t.columns.len());
            all.insert((i, as_text(&r[0])), Row { v: v.iter().map(json_of).collect(), quiet: quiet.iter().map(json_of).collect() });
        }
    }
    Ok(all)
}

fn get(db: &Db, kind: &Kind, k: &Key, far: bool) -> Result<Option<Row>, AppError> {
    Ok(read(db, kind, Some(k), far)?.remove(k))
}

fn write(db: &Db, kind: &Kind, k: &Key, row: &Row) -> Result<(), AppError> {
    let t = &kind.tables[k.0];
    let columns = [t.columns, t.quiet].concat();
    let mut p = vec![Value::text(k.1.as_str()), Value::text(USER)];
    p.extend(row.v.iter().chain(&row.quiet).zip(&columns).map(|(v, c)| value_of(v, t.blobs.contains(c))));
    let set: Vec<String> = columns.iter().enumerate().map(|(i, c)| format!("{c} = ?{}", i + 3)).collect();
    if db.execute(&format!("UPDATE {} SET {} WHERE id = ?1 AND user_id = ?2", t.name, set.join(", ")), &p)? == 0 {
        let marks: Vec<String> = (0..columns.len()).map(|i| format!("?{}", i + 3)).collect();
        db.execute(&format!("INSERT INTO {} (id, user_id, {}) VALUES (?1, ?2, {})", t.name, columns.join(", "), marks.join(", ")), &p)?;
    }
    kinds::written(db, t, &k.1)
}

fn delete(db: &Db, kind: &Kind, k: &Key) -> Result<(), AppError> {
    let t = &kind.tables[k.0];
    kinds::leaving(db, t, &k.1)?;
    db.execute(&format!("DELETE FROM {} WHERE id = ?1 AND user_id = ?2", t.name), &[Value::text(k.1.as_str()), Value::text(USER)]).map(|_| ())
}

/// Runs `f` with nobody else writing.
fn alone<T>(db: &Db, f: impl FnOnce() -> Result<T, AppError>) -> Result<T, AppError> {
    db.execute("BEGIN IMMEDIATE", &[])?;
    let r = f();
    db.execute(if r.is_ok() { "COMMIT" } else { "ROLLBACK" }, &[])?;
    r
}

/// Which copy this is: one that was lost and begun again has another name, and is not taken
/// for one whose rows were all deleted.
fn copy(db: &Db) -> Result<String, AppError> {
    db.execute("CREATE TABLE IF NOT EXISTS phone_copy (id TEXT NOT NULL)", &[])?;
    db.execute("INSERT INTO phone_copy SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM phone_copy)", &[Value::text(uuid::Uuid::new_v4().to_string())])?;
    Ok(db.query("SELECT id FROM phone_copy", &[])?.first().map(|r| as_text(&r[0])).unwrap_or_default())
}

/// Tells two versions of the app apart that do not have the same columns.
fn shape(kind: &Kind) -> String {
    fnv(&kind.tables.iter().map(|t| format!("{} {} {};", t.name, t.columns.join(","), t.quiet.join(","))).collect::<String>())
}

fn merge(t: &Table, base: Option<&Vec<Json>>, mine: &Row, theirs: &Row) -> Row {
    let theirs_last = theirs.at(t) > mine.at(t);
    let (sm, st) = (mine.short(t), theirs.short(t));
    let v = (0..t.columns.len())
        .map(|i| {
            let b = base.map(|b| &b[i]);
            if sm[i] == st[i] || b == Some(&st[i]) {
                return mine.v[i].clone();
            }
            if b == Some(&sm[i]) {
                return theirs.v[i].clone();
            }
            let (new, old) = if theirs_last { (&theirs.v[i], &mine.v[i]) } else { (&mine.v[i], &theirs.v[i]) };
            match (new.as_str(), old.as_str()) {
                (Some(n), Some(o)) if t.texts.contains(&t.columns[i]) => match b.and_then(Json::as_str).and_then(|b| lite_notes_core::sync::weave(b, n, o)) {
                    Some(w) => w.into(),
                    None if n.contains(o) => n.into(),
                    None if o.contains(n) => o.into(),
                    None => format!("{n}\n\n{o}").into(),
                },
                _ => new.clone(),
            }
        })
        .collect();
    Row { v, quiet: if theirs_last { theirs.quiet.clone() } else { mine.quiet.clone() } }
}

// ---------- the phone ----------

/// The phone's side: it answers.
pub struct Far(pub &'static Kind);

impl Far {
    /// The answer, and whether something changed here.
    pub fn hear(&self, db: &Db, v: &Json) -> Result<(Option<Json>, bool), AppError> {
        let kind = self.0;
        let answer = match v["do"].as_str() {
            Some("list") => {
                let have: Vec<Json> = read(db, kind, None, true)?.iter().map(|(k, r)| json!([k.0, k.1, r.hash()])).collect();
                json!({"is": "list", "copy": copy(db)?, "shape": shape(kind), "have": have})
            }
            Some("get") => {
                let (mut rows, mut size) = (Vec::new(), 0);
                for k in v["rows"].as_array().into_iter().flatten().filter_map(key) {
                    if let Some(r) = get(db, kind, &k, true)? {
                        let p = r.pack(&k);
                        size += p.to_string().len();
                        rows.push(p);
                    }
                    if size > LOAD {
                        break;
                    }
                }
                json!({"is": "rows", "rows": rows})
            }
            Some("put") => {
                let first = v["first"] == true;
                let (kept, changed) = alone(db, || {
                    let (mut kept, mut changed) = (Vec::new(), false);
                    for m in v["rows"].as_array().into_iter().flatten() {
                        let Some(k) = m["t"].as_u64().zip(m["id"].as_str()).and_then(|(t, id)| key(&json!([t, id]))).filter(|k| k.0 < kind.tables.len()) else { continue };
                        // Changed here in the meantime: the next round sees it.
                        if get(db, kind, &k, true)?.map(|r| r.hash()).as_deref() != m["was"].as_str() {
                            continue;
                        }
                        if m["v"].is_null() {
                            delete(db, kind, &k)?;
                        } else if let Some((k, row)) = Row::unpack(kind, m) {
                            if first {
                                kinds::first_default(db, &kind.tables[k.0], &k.1, &row)?;
                            }
                            write(db, kind, &k, &row)?;
                        } else {
                            continue;
                        }
                        changed = true;
                        kept.push(json!([k.0, k.1]));
                    }
                    Ok((kept, changed))
                })?;
                return Ok((Some(json!({"is": "kept", "rows": kept})), changed));
            }
            _ => return Ok((None, false)),
        };
        Ok((Some(answer), false))
    }
}

fn key(v: &Json) -> Option<Key> {
    Some((usize::try_from(v[0].as_u64()?).ok()?, v[1].as_str().filter(|i| good_id(i))?.to_string()))
}

// ---------- the computer ----------

/// The rows as both had them last.
#[derive(Default, Clone)]
pub struct Base {
    copy: String,
    rows: BTreeMap<Key, (String, Vec<Json>)>,
}

impl Base {
    pub fn load(v: &Json) -> Base {
        let rows = v["rows"].as_array().into_iter().flatten().filter_map(|r| Some((key(r)?, (r[2].as_str()?.to_string(), r[3].as_array()?.clone())))).collect();
        Base { copy: v["copy"].as_str().unwrap_or("").into(), rows }
    }

    pub fn save(&self) -> Json {
        json!({"copy": self.copy, "rows": self.rows.iter().map(|(k, (h, v))| json!([k.0, k.1, h, v])).collect::<Vec<_>>()})
    }
}

#[derive(Default)]
pub struct Done {
    /// For the phone.
    pub say: Option<Json>,
    /// Something changed on this computer.
    pub changed: bool,
    /// The base moved: worth keeping.
    pub agreed: bool,
}

/// The computer's side: it leads.
pub struct Near {
    kind: &'static Kind,
    pub base: Base,
    /// A round is on; what changes meanwhile waits for the next.
    on: bool,
    again: bool,
    first: bool,
    rounds: u32,
    theirs: BTreeMap<Key, String>,
    get: BTreeSet<Key>,
    put: BTreeSet<Key>,
    /// On their way: what the phone has once it kept them.
    sent: BTreeMap<Key, Option<Row>>,
    worked: bool,
}

impl Near {
    pub fn new(kind: &'static Kind, base: Base) -> Near {
        Near { kind, base, on: false, again: false, first: false, rounds: 0, theirs: BTreeMap::new(), get: BTreeSet::new(), put: BTreeSet::new(), sent: BTreeMap::new(), worked: false }
    }

    /// Something changed, or the phone just came.
    pub fn start(&mut self) -> Option<Json> {
        self.rounds = 0;
        if self.on {
            self.again = true;
            return None;
        }
        self.on = true;
        Some(json!({"do": "list"}))
    }

    pub fn hear(&mut self, db: &Db, v: &Json) -> Result<Done, AppError> {
        let mut d = Done::default();
        match v["is"].as_str() {
            Some("changed") => {
                d.say = self.start();
                return Ok(d);
            }
            _ if !self.on => return Ok(d),
            Some("list") => {
                // Not the same version of the app: apart until one is updated.
                if v["shape"] != shape(self.kind).as_str() {
                    self.on = false;
                    return Ok(d);
                }
                self.listed(db, v, &mut d)?;
            }
            Some("rows") => {
                let rows: Vec<_> = v["rows"].as_array().into_iter().flatten().filter_map(|r| Row::unpack(self.kind, r)).collect();
                // Gone or changed there since the list: the next round.
                if rows.is_empty() {
                    self.get.clear();
                }
                alone(db, || rows.into_iter().try_for_each(|(k, r)| self.got(db, k, r, &mut d)))?;
            }
            Some("kept") => {
                for k in v["rows"].as_array().into_iter().flatten().filter_map(key) {
                    if let Some(r) = self.sent.remove(&k) {
                        self.agree(k, r.as_ref(), &mut d);
                    }
                }
                self.sent.clear();
            }
            _ => return Ok(d),
        }
        d.say = self.next(db)?;
        Ok(d)
    }

    fn agree(&mut self, k: Key, r: Option<&Row>, d: &mut Done) {
        let new = r.map(|r| (r.hash(), r.short(&self.kind.tables[k.0])));
        if self.base.rows.get(&k) != new.as_ref() {
            d.agreed = true;
            match new {
                Some(n) => drop(self.base.rows.insert(k, n)),
                None => drop(self.base.rows.remove(&k)),
            }
        }
    }

    fn listed(&mut self, db: &Db, v: &Json, d: &mut Done) -> Result<(), AppError> {
        let copy = v["copy"].as_str().unwrap_or("");
        if self.base.copy != copy {
            self.base = Base { copy: copy.into(), rows: BTreeMap::new() };
        }
        self.first = self.base.rows.is_empty();
        self.worked = false;
        (self.get, self.put) = Default::default();
        self.sent.clear();
        self.theirs = v["have"].as_array().into_iter().flatten().filter_map(|r| Some((key(r).filter(|k| k.0 < self.kind.tables.len())?, r[2].as_str()?.to_string()))).collect();
        alone(db, || {
            let mine = read(db, self.kind, None, false)?;
            let keys: BTreeSet<Key> = mine.keys().chain(self.theirs.keys()).chain(self.base.rows.keys()).cloned().collect();
            // A calendar the phone took away and this computer keeps: its events are not deleted.
            let mut held = BTreeSet::new();
            for k in keys {
                let m = mine.get(&k);
                let (mh, th, bh) = (m.map(Row::hash), self.theirs.get(&k).cloned(), self.base.rows.get(&k).map(|b| b.0.clone()));
                if mh == th {
                    self.agree(k, m, d);
                } else if th == bh {
                    self.put.insert(k);
                } else if th.is_some() {
                    self.get.insert(k);
                } else if mh != bh {
                    // Deleted there, changed here: it stays.
                    self.put.insert(k);
                } else {
                    let t = &self.kind.tables[k.0];
                    let of_held = t.name == "calendar_events" && m.and_then(|m| m.v[0].as_str()).is_some_and(|c| held.contains(c));
                    if of_held || kinds::refuses(db, t, &k.1, None)? {
                        held.insert(k.1.clone());
                        self.put.insert(k);
                    } else {
                        delete(db, self.kind, &k)?;
                        self.agree(k, None, d);
                        d.changed = true;
                    }
                }
            }
            Ok(())
        })
    }

    fn got(&mut self, db: &Db, k: Key, theirs: Row, d: &mut Done) -> Result<(), AppError> {
        self.get.remove(&k);
        let t = &self.kind.tables[k.0];
        self.theirs.insert(k.clone(), theirs.hash());
        let mine = get(db, self.kind, &k, false)?;
        if kinds::refuses(db, t, &k.1, Some(&theirs))? {
            if mine.is_some() {
                self.put.insert(k);
            }
            return Ok(());
        }
        let mut new = match &mine {
            Some(m) => merge(t, self.base.rows.get(&k).map(|b| &b.1), m, &theirs),
            None => theirs.clone(),
        };
        kinds::fit(db, t, &mut new)?;
        if mine.as_ref().is_none_or(|m| m.hash() != new.hash()) {
            write(db, self.kind, &k, &new)?;
            d.changed = true;
        }
        if new.hash() == theirs.hash() {
            self.worked = true;
            self.agree(k, Some(&new), d);
        } else {
            self.put.insert(k);
        }
        Ok(())
    }

    fn next(&mut self, db: &Db) -> Result<Option<Json>, AppError> {
        if !self.get.is_empty() {
            let rows: Vec<Json> = self.get.iter().take(ASKED).map(|k| json!([k.0, k.1])).collect();
            return Ok(Some(json!({"do": "get", "rows": rows})));
        }
        let (mut rows, mut size) = (Vec::new(), 0);
        while let Some(k) = self.put.pop_first() {
            let mine = get(db, self.kind, &k, false)?;
            let mut p = mine.as_ref().map_or_else(|| json!({"t": k.0, "id": k.1, "v": null}), |m| m.pack(&k));
            p["was"] = json!(self.theirs.get(&k));
            size += p.to_string().len();
            rows.push(p);
            self.sent.insert(k, mine);
            if size > LOAD {
                break;
            }
        }
        if !rows.is_empty() {
            self.worked = true;
            return Ok(Some(json!({"do": "put", "rows": rows, "first": self.first})));
        }
        self.rounds += 1;
        if (self.worked || self.again) && self.rounds < ROUNDS {
            self.again = false;
            return Ok(Some(json!({"do": "list"})));
        }
        self.on = false;
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
