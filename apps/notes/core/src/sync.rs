//! Two copies of the notes made one: the computer's and a phone's, each changed on its own
//! while the two were apart.
//!
//! The computer leads ([`Near`]) and the phone answers ([`Far`]), in JSON messages: `do`
//! from the computer, `is` from the phone. The computer keeps the notes as they were when
//! the two last agreed ([`Base`]): who differs from that is who changed. A round is
//!
//! 1. `list`: what the phone has, as hashes;
//! 2. `get`: the notes changed there; those changed on one side only are taken, the others
//!    are merged field by field and the text line by line;
//! 3. `put`: what is newer here, each kept only if the phone's is still the one listed;
//! 4. again from 1, until nothing is left to do; then the pictures, in pieces.
//!
//! It may break off anywhere: the base only moves when both have the same note. Nothing a
//! person wrote is lost: where the same lines were changed on both sides the older text
//! becomes a note of its own, and a note that is gone on one side without having been in
//! the trash goes to the trash of the other.

use std::collections::{BTreeMap, BTreeSet};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};
use serde_json::{json, Value as Json};

use crate::store::{self, Note};

/// Notes in one message, at most, in bytes of text.
const LOAD: usize = 1024 * 1024;
const PIECE: usize = 192 * 1024;
/// Rounds one after the other before waiting for the next change: a guard, never needed.
const ROUNDS: u32 = 12;

type Hashes = BTreeMap<String, String>;

/// What a person would see changed in a note. (Not when: two copies of one note are the
/// same whenever they were written.)
pub fn hash(n: &Note) -> String {
    let all = json!([n.title, n.body, n.extra_tags, n.color, n.pinned, n.archived, n.trashed_at.is_some()]).to_string();
    // FNV-1a: it tells versions apart, nobody has to be kept from forging one.
    let h = all.bytes().fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128, |h, b| (h ^ u128::from(b)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b));
    format!("{h:032x}")
}

fn pack(n: &Note) -> Json {
    json!({"id": n.id, "title": n.title, "body": n.body, "extra": n.extra_tags, "color": n.color, "pinned": n.pinned, "archived": n.archived,
        "trashed": n.trashed_at, "created": n.created_at, "updated": n.updated_at})
}

/// `None`: not a note.
fn unpack(v: &Json) -> Option<Note> {
    let s = |k: &str| v[k].as_str().map(str::to_string);
    let id = s("id").filter(|i| good_id(i))?;
    Some(Note {
        id,
        title: s("title")?,
        body: s("body")?,
        tags: Vec::new(),
        extra_tags: v["extra"].as_array()?.iter().filter_map(|t| t.as_str().map(str::to_string)).collect(),
        color: s("color")?,
        pinned: v["pinned"].as_bool()?,
        archived: v["archived"].as_bool()?,
        trashed_at: s("trashed").filter(|t| good_time(t)),
        created_at: s("created").filter(|t| good_time(t))?,
        updated_at: s("updated").filter(|t| good_time(t))?,
    })
}

fn good_id(i: &str) -> bool {
    (1..=64).contains(&i.len()) && i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn good_time(t: &str) -> bool {
    t.len() == 24 && t.is_ascii() && t.ends_with('Z')
}

fn all(db: &Db, uid: &str) -> Result<BTreeMap<String, Note>, AppError> {
    let ids = db.query("SELECT id FROM notes WHERE user_id = ?1", &[Value::text(uid)])?;
    ids.iter().filter_map(|r| store::get(db, uid, &as_text(&r[0])).transpose()).map(|n| n.map(|n| (n.id.clone(), n))).collect()
}

/// Which copy this is: one that was lost and begun again has another name, and is not
/// taken for one whose notes were all deleted.
fn copy(db: &Db) -> Result<String, AppError> {
    db.execute("CREATE TABLE IF NOT EXISTS notes_copy (id TEXT NOT NULL)", &[])?;
    db.execute("INSERT INTO notes_copy SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM notes_copy)", &[Value::text(uuid::Uuid::new_v4().to_string())])?;
    Ok(db.query("SELECT id FROM notes_copy", &[])?.first().map(|r| as_text(&r[0])).unwrap_or_default())
}

/// Pictures by id, with their note.
fn pictures(db: &Db, uid: &str) -> Result<BTreeMap<String, String>, AppError> {
    let rows = db.query("SELECT id, note_id FROM notes_attachments WHERE user_id = ?1", &[Value::text(uid)])?;
    Ok(rows.iter().map(|r| (as_text(&r[0]), as_text(&r[1]))).collect())
}

/// Runs `f` with nobody else writing.
fn alone<T>(db: &Db, f: impl FnOnce() -> Result<T, AppError>) -> Result<T, AppError> {
    db.execute("BEGIN IMMEDIATE", &[])?;
    let r = f();
    db.execute(if r.is_ok() { "COMMIT" } else { "ROLLBACK" }, &[])?;
    r
}

/// Deletes the note, or puts it in the trash when it never was there.
fn let_go(db: &Db, uid: &str, n: &Note) -> Result<(), AppError> {
    if n.trashed_at.is_some() || (n.title.trim().is_empty() && n.body.trim().is_empty()) {
        store::purge(db, uid, &n.id)?;
    } else {
        store::trash(db, uid, &n.id)?;
    }
    Ok(())
}

/// A piece of a picture, from `at`.
fn piece(db: &Db, uid: &str, id: &str, at: usize) -> Result<Json, AppError> {
    let r = db.query(
        "SELECT note_id, name, mime, size, substr(data, ?3, ?4) FROM notes_attachments WHERE id = ?1 AND user_id = ?2",
        &[Value::text(id), Value::text(uid), Value::Int(at as i64 + 1), Value::Int(PIECE as i64)],
    )?;
    let r = r.first().ok_or_else(|| AppError::NotFound("picture not found".into()))?;
    let data = if let Value::Blob(b) = &r[4] { B64.encode(b) } else { String::new() };
    Ok(json!({"id": id, "note": as_text(&r[0]), "name": as_text(&r[1]), "mime": as_text(&r[2]), "size": as_int(&r[3]), "at": at, "data": data}))
}

/// The picture on its way here.
#[derive(Default)]
struct Coming {
    id: String,
    data: Vec<u8>,
}

impl Coming {
    /// Adds a piece. How much there is now; `None`: it does not fit, the picture is given up.
    fn add(&mut self, db: &Db, uid: &str, v: &Json) -> Result<Option<(usize, bool)>, AppError> {
        let (Some(id), Some(at), Some(size)) = (v["id"].as_str(), v["at"].as_u64(), v["size"].as_u64()) else { return Ok(None) };
        if at == 0 {
            *self = Coming { id: id.into(), data: Vec::new() };
        }
        let Ok(b) = B64.decode(v["data"].as_str().unwrap_or("")) else { return Ok(None) };
        if self.id != id || at as usize != self.data.len() || b.is_empty() || size as usize > store::MAX_ATTACHMENT || self.data.len() + b.len() > size as usize {
            return Ok(None);
        }
        self.data.extend(b);
        if self.data.len() < size as usize {
            return Ok(Some((self.data.len(), false)));
        }
        let data = std::mem::take(&mut self.data);
        let s = |k: &str| v[k].as_str().unwrap_or("");
        store::put_attachment(db, uid, id, s("note"), s("name"), s("mime"), data)?;
        Ok(Some((size as usize, true)))
    }
}

// ---------- the phone ----------

#[derive(Default)]
pub struct Far {
    coming: Coming,
}

impl Far {
    /// The answer to the computer, and whether notes changed here.
    pub fn hear(&mut self, db: &Db, uid: &str, v: &Json) -> Result<(Option<Json>, bool), AppError> {
        Ok(match v["do"].as_str().unwrap_or("") {
            "list" => {
                let notes: Hashes = all(db, uid)?.into_iter().map(|(id, n)| (id, hash(&n))).collect();
                (Some(json!({"is": "list", "copy": copy(db)?, "notes": notes, "pictures": pictures(db, uid)?})), false)
            }
            "get" => {
                let (mut out, mut room) = (Vec::new(), LOAD);
                for id in v["ids"].as_array().into_iter().flatten().filter_map(Json::as_str) {
                    let Some(n) = store::get(db, uid, id)? else { continue };
                    out.push(pack(&n));
                    room = room.saturating_sub(n.body.len() + 300);
                    if room == 0 {
                        break;
                    }
                }
                (Some(json!({"is": "notes", "notes": out})), false)
            }
            "put" => {
                let mut have = BTreeMap::new();
                let mut changed = false;
                for p in v["notes"].as_array().into_iter().flatten() {
                    let was = p["was"].as_str();
                    let new = unpack(&p["note"]);
                    let Some(id) = new.as_ref().map(|n| n.id.clone()).or_else(|| p["gone"].as_str().map(str::to_string)) else { continue };
                    let now = alone(db, || {
                        let cur = store::get(db, uid, &id)?;
                        // Changed since it was listed: the next round sees it.
                        if cur.as_ref().map(hash).as_deref() == was {
                            match (&new, &cur) {
                                (Some(n), _) => store::put(db, uid, n)?,
                                (None, Some(c)) => let_go(db, uid, c)?,
                                (None, None) => {}
                            }
                            changed = true;
                        }
                        Ok(store::get(db, uid, &id)?.as_ref().map(hash))
                    })?;
                    have.insert(id, now);
                }
                (Some(json!({"is": "have", "notes": have})), changed)
            }
            "piece" => {
                let (id, at) = (v["id"].as_str().unwrap_or(""), v["at"].as_u64().unwrap_or(0) as usize);
                let mut p = piece(db, uid, id, at).unwrap_or_else(|_| json!({"id": id, "none": true}));
                p["is"] = json!("piece");
                (Some(p), false)
            }
            "keep" => {
                let r = self.coming.add(db, uid, v)?;
                (Some(json!({"is": "kept", "id": v["id"], "at": r.map(|r| r.0)})), r.is_some_and(|r| r.1))
            }
            _ => (None, false),
        })
    }
}

// ---------- the computer ----------

/// The notes as they were when the two copies last agreed.
#[derive(Default)]
pub struct Base {
    /// The two copies it speaks of.
    of: (String, String),
    notes: BTreeMap<String, Note>,
}

impl Base {
    pub fn load(v: &Json) -> Base {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Base { of: (s("here"), s("there")), notes: v["notes"].as_array().into_iter().flatten().filter_map(unpack).map(|n| (n.id.clone(), n)).collect() }
    }

    pub fn save(&self) -> Json {
        json!({"here": self.of.0, "there": self.of.1, "notes": self.notes.values().map(pack).collect::<Vec<_>>()})
    }

    fn hash(&self, id: &str) -> Option<String> {
        self.notes.get(id).map(hash)
    }

    fn set(&mut self, id: &str, n: Option<Note>) {
        match n {
            Some(n) => drop(self.notes.insert(id.into(), n)),
            None => drop(self.notes.remove(id)),
        }
    }
}

/// What came of a message.
#[derive(Default)]
pub struct Done {
    pub say: Option<Json>,
    /// Notes changed here: who shows them reads them again.
    pub changed: bool,
    /// The base is another: to be saved.
    pub agreed: bool,
}

#[derive(Default)]
pub struct Near {
    pub base: Base,
    there: Hashes,
    pictures: BTreeMap<String, String>,
    /// Notes to ask for and to send still, in this round; and those sent, as they were.
    get: Vec<String>,
    put: Vec<(String, Option<Note>)>,
    sent: BTreeMap<String, Option<Note>>,
    busy: bool,
    /// Something changed during the round.
    again: bool,
    rounds: u32,
    coming: Coming,
}

impl Near {
    pub fn new(base: Base) -> Near {
        Near { base, ..Near::default() }
    }

    /// The talk began, or notes changed on either side.
    pub fn start(&mut self) -> Option<Json> {
        self.rounds = 0;
        if std::mem::replace(&mut self.busy, true) {
            self.again = true;
            return None;
        }
        Some(json!({"do": "list"}))
    }

    pub fn hear(&mut self, db: &Db, uid: &str, v: &Json) -> Result<Done, AppError> {
        let mut d = Done::default();
        match v["is"].as_str().unwrap_or("") {
            "changed" => d.say = self.start(),
            "list" => {
                self.listed(db, uid, v, &mut d)?;
                d.say = self.next(db, uid)?;
            }
            "notes" => {
                let asked: BTreeSet<String> = std::mem::take(&mut self.get).into_iter().collect();
                let mut left = asked.clone();
                for n in v["notes"].as_array().into_iter().flatten().filter_map(unpack).filter(|n| asked.contains(&n.id)) {
                    left.remove(&n.id);
                    self.got(db, uid, n, &mut d)?;
                }
                // What did not fit; an answer without any ends it.
                if left.len() < asked.len() {
                    self.get = left.into_iter().collect();
                }
                d.say = self.next(db, uid)?;
            }
            "have" => {
                for (id, n) in std::mem::take(&mut self.sent) {
                    if v["notes"].get(&id).is_some_and(|h| h.as_str() == n.as_ref().map(hash).as_deref()) {
                        self.base.set(&id, n);
                        d.agreed = true;
                    }
                }
                d.say = self.next(db, uid)?;
            }
            "piece" => {
                let id = v["id"].as_str().unwrap_or("").to_string();
                match self.coming.add(db, uid, v)? {
                    Some((at, false)) => d.say = Some(json!({"do": "piece", "id": id, "at": at})),
                    r => {
                        d.changed = r.is_some();
                        self.pictures.insert(id, String::new());
                        d.say = self.picture(db, uid)?;
                    }
                }
            }
            "kept" => {
                let id = v["id"].as_str().unwrap_or("").to_string();
                let size = db.query("SELECT size FROM notes_attachments WHERE id = ?1", &[Value::text(&id)])?.first().map_or(0, |r| as_int(&r[0]));
                match v["at"].as_i64().filter(|at| *at < size) {
                    Some(at) => d.say = Some(keep(piece(db, uid, &id, at as usize)?)),
                    None => {
                        self.pictures.insert(id, String::new());
                        d.say = self.picture(db, uid)?;
                    }
                }
            }
            _ => {}
        }
        Ok(d)
    }

    /// Who changed what, from the phone's list.
    fn listed(&mut self, db: &Db, uid: &str, v: &Json, d: &mut Done) -> Result<(), AppError> {
        let map = |k: &str| -> Hashes { v[k].as_object().into_iter().flatten().filter(|(id, _)| good_id(id)).filter_map(|(id, h)| Some((id.clone(), h.as_str()?.to_string()))).collect() };
        self.there = map("notes");
        self.pictures = map("pictures");
        let of = (copy(db)?, v["copy"].as_str().unwrap_or("").to_string());
        if self.base.of != of {
            self.base = Base { of, notes: BTreeMap::new() };
            d.agreed = true;
        }
        (self.get, self.put) = (Vec::new(), Vec::new());
        self.sent.clear();
        let here = all(db, uid)?;
        let ids: BTreeSet<String> = here.keys().chain(self.there.keys()).chain(self.base.notes.keys()).cloned().collect();
        for id in ids {
            let (mine, theirs, base) = (here.get(&id), self.there.get(&id), self.base.hash(&id));
            let my = mine.map(hash);
            if my.as_ref() == theirs {
                if my != base {
                    self.base.set(&id, mine.cloned());
                    d.agreed = true;
                }
            } else if theirs.is_some() && theirs != base.as_ref() {
                self.get.push(id);
            } else if theirs.is_none() && base.is_some() && my == base {
                // Deleted there.
                if let Some(n) = mine {
                    alone(db, || let_go(db, uid, n))?;
                    d.changed = true;
                    match store::get(db, uid, &id)? {
                        // In the trash instead: there too.
                        Some(n) => self.put.push((id, Some(n))),
                        None => {
                            self.base.set(&id, None);
                            d.agreed = true;
                        }
                    }
                }
            } else {
                self.put.push((id, mine.cloned()));
            }
        }
        Ok(())
    }

    /// A note that changed on the phone.
    fn got(&mut self, db: &Db, uid: &str, theirs: Note, d: &mut Done) -> Result<(), AppError> {
        let id = theirs.id.clone();
        let was = hash(&theirs);
        self.there.insert(id.clone(), was.clone());
        let base = self.base.notes.get(&id).cloned();
        let (now, extra) = alone(db, || {
            let mine = store::get(db, uid, &id)?;
            let (new, extra) = match &mine {
                Some(m) if base.as_ref().map(hash) != Some(hash(m)) && hash(m) != was => merge(base.as_ref(), m, &theirs),
                _ => (theirs.clone(), None),
            };
            if mine.as_ref().map(hash) != Some(hash(&new)) {
                store::put(db, uid, &new)?;
            }
            if let Some(n) = &extra {
                store::put(db, uid, n)?;
            }
            // (As the store keeps it: a colour or a title may have been cleaned.)
            Ok((store::get(db, uid, &id)?, extra))
        })?;
        d.changed = true;
        if now.as_ref().map(hash).as_ref() == Some(&was) {
            self.base.set(&id, now);
            d.agreed = true;
        } else {
            self.put.push((id, now));
        }
        self.put.extend(extra.map(|n| (n.id.clone(), Some(n))));
        Ok(())
    }

    /// The next message of the round, or of the next one.
    fn next(&mut self, db: &Db, uid: &str) -> Result<Option<Json>, AppError> {
        if !self.get.is_empty() {
            return Ok(Some(json!({"do": "get", "ids": self.get})));
        }
        if !self.put.is_empty() {
            let (mut out, mut room) = (Vec::new(), LOAD);
            while let Some((id, n)) = self.put.pop() {
                let was = self.there.get(&id);
                room = room.saturating_sub(n.as_ref().map_or(0, |n| n.body.len()) + 300);
                out.push(match &n {
                    Some(n) => json!({"was": was, "note": pack(n)}),
                    None => json!({"was": was, "gone": id}),
                });
                self.sent.insert(id, n);
                if room == 0 {
                    break;
                }
            }
            self.again = true;
            return Ok(Some(json!({"do": "put", "notes": out})));
        }
        if std::mem::take(&mut self.again) && self.rounds < ROUNDS {
            self.rounds += 1;
            return Ok(Some(json!({"do": "list"})));
        }
        self.picture(db, uid)
    }

    /// The next picture that only one of the two has. (`pictures` of the phone, with those
    /// that were tried in this round.)
    fn picture(&mut self, db: &Db, uid: &str) -> Result<Option<Json>, AppError> {
        // Notes go first.
        if std::mem::take(&mut self.again) && self.rounds < ROUNDS {
            self.rounds += 1;
            return Ok(Some(json!({"do": "list"})));
        }
        let here = pictures(db, uid)?;
        if let Some((id, _)) = here.iter().find(|(id, note)| !self.pictures.contains_key(*id) && self.base.notes.contains_key(*note)) {
            return Ok(Some(keep(piece(db, uid, id, 0)?)));
        }
        if let Some((id, _)) = self.pictures.iter().find(|(id, note)| !here.contains_key(*id) && self.base.notes.contains_key(*note)) {
            return Ok(Some(json!({"do": "piece", "id": id, "at": 0})));
        }
        self.busy = false;
        Ok(None)
    }
}

fn keep(mut p: Json) -> Json {
    p["do"] = json!("keep");
    p
}

/// One note of two, and a second one for a text that does not fit in.
fn merge(base: Option<&Note>, a: &Note, b: &Note) -> (Note, Option<Note>) {
    let (new, old) = if b.updated_at > a.updated_at { (b, a) } else { (a, b) };
    let mut out = new.clone();
    let Some(base) = base else {
        // The same note without a common past: both texts stay.
        return (out, (old.body != new.body).then(|| apart(old)));
    };
    macro_rules! field {
        ($($f:ident)*) => { $( if new.$f == base.$f { out.$f = old.$f.clone(); } )* };
    }
    field!(title extra_tags color pinned archived);
    let mut extra = None;
    if new.body == base.body {
        out.body = old.body.clone();
    } else if old.body != base.body && old.body != new.body {
        match weave(&base.body, &old.body, &new.body) {
            Some(t) => out.body = t,
            None => extra = Some(apart(old)),
        }
    }
    // Thrown away on one side and written on, on the other: it is still wanted.
    if new.trashed_at.is_some() != old.trashed_at.is_some() {
        let (gone, kept) = if new.trashed_at.is_some() { (new, old) } else { (old, new) };
        let wanted = base.trashed_at.is_some() || kept.body != base.body || kept.title != base.title;
        out.trashed_at = if wanted { None } else { gone.trashed_at.clone() };
    }
    (out, extra)
}

fn apart(n: &Note) -> Note {
    Note { id: uuid::Uuid::new_v4().to_string(), title: format!("{} (2)", n.display_title()), trashed_at: None, ..n.clone() }
}

/// The changes of both texts, line by line. `None`: they touch the same lines.
pub fn weave(base: &str, a: &str, b: &str) -> Option<String> {
    let lines = |s: &str| s.split('\n').map(str::to_string).collect::<Vec<_>>();
    let (base, a, b) = (lines(base), lines(a), lines(b));
    let (ha, hb) = (hunks(&base, &a)?, hunks(&base, &b)?);
    let (mut out, mut at, mut i, mut j) = (Vec::new(), 0, 0, 0);
    while i < ha.len() || j < hb.len() {
        let (h, of) = match (ha.get(i), hb.get(j)) {
            (Some(x), Some(y)) => {
                if x.from == y.from && x.to == y.to && a[x.new.clone()] == b[y.new.clone()] {
                    j += 1;
                } else if x.from.max(y.from) < x.to.min(y.to) || x.from == y.from {
                    return None;
                }
                if (x.from, x.to) <= (y.from, y.to) { (x, &a) } else { (y, &b) }
            }
            (Some(x), None) => (x, &a),
            (None, Some(y)) => (y, &b),
            (None, None) => break,
        };
        if std::ptr::eq(of, &a) { i += 1 } else { j += 1 }
        out.extend_from_slice(base.get(at..h.from)?);
        out.extend_from_slice(&of[h.new.clone()]);
        at = h.to;
    }
    out.extend_from_slice(&base[at..]);
    Some(out.join("\n"))
}

/// Lines `from..to` of the old text became `new`.
struct Hunk {
    from: usize,
    to: usize,
    new: std::ops::Range<usize>,
}

fn hunks(old: &[String], new: &[String]) -> Option<Vec<Hunk>> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    let w = b.len() + 1;
    // Two very long texts, rewritten: not worth the memory.
    if a.len().saturating_mul(w) > 16_000_000 {
        return None;
    }
    // The longest common lines from (i, j) on.
    let mut len = vec![0u32; (a.len() + 1) * w];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            len[i * w + j] = if a[i] == b[j] { len[(i + 1) * w + j + 1] + 1 } else { len[(i + 1) * w + j].max(len[i * w + j + 1]) };
        }
    }
    let (mut out, mut i, mut j) = (Vec::new(), 0, 0);
    while i < a.len() || j < b.len() {
        let (i0, j0) = (i, j);
        while (i < a.len() || j < b.len()) && !(i < a.len() && j < b.len() && a[i] == b[j]) {
            if j == b.len() || (i < a.len() && len[(i + 1) * w + j] >= len[i * w + j + 1]) { i += 1 } else { j += 1 }
        }
        if (i0, j0) != (i, j) {
            out.push(Hunk { from: head + i0, to: head + i, new: head + j0..head + j });
        }
        while i < a.len() && j < b.len() && a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{tests::test_db, NewNote, Patch};

    const U: &str = "local";

    struct Two {
        pc: Db,
        phone: Db,
        near: Near,
        far: Far,
        files: Vec<std::path::PathBuf>,
    }

    impl Drop for Two {
        fn drop(&mut self) {
            for f in &self.files {
                let _ = std::fs::remove_file(f);
            }
        }
    }

    impl Two {
        fn new() -> Two {
            let ((pc, a), (phone, b)) = (test_db(true), test_db(true));
            Two { pc, phone, near: Near::default(), far: Far::default(), files: vec![a, b] }
        }

        /// Until nothing is left to say; breaks off after `most` messages.
        fn meet(&mut self, most: usize) -> usize {
            // The base goes through its file, and a new talk begins.
            self.near = Near::new(Base::load(&self.near.base.save()));
            let mut m = self.near.start();
            for n in 0..most {
                let Some(v) = m else { return n };
                let (Some(a), _) = self.far.hear(&self.phone, U, &v).unwrap() else { panic!("{v}") };
                m = self.near.hear(&self.pc, U, &a).unwrap().say;
            }
            most
        }

        fn same(&self) -> Vec<(String, String)> {
            let of = |db| all(db, U).unwrap().into_values().map(|n| (n.id.clone(), n.title.clone(), n.body.clone(), n.tags.clone(), n.trashed_at.is_some(), n.updated_at.clone())).collect::<Vec<_>>();
            assert_eq!(of(&self.pc), of(&self.phone));
            let mut v: Vec<_> = of(&self.pc).into_iter().filter(|n| !n.4).map(|n| (n.1, n.2)).collect();
            v.sort();
            v
        }
    }

    fn write(db: &Db, title: &str, body: &str) -> String {
        std::thread::sleep(std::time::Duration::from_millis(3));
        store::create(db, U, NewNote { title: title.into(), body: body.into(), ..Default::default() }).unwrap().id
    }

    fn body(db: &Db, id: &str, b: &str) {
        std::thread::sleep(std::time::Duration::from_millis(3));
        store::update(db, U, id, Patch { body: Some(b.into()), ..Default::default() }).unwrap();
    }

    fn text(db: &Db, id: &str) -> String {
        store::get(db, U, id).unwrap().unwrap().body
    }

    #[test]
    fn notes_written_apart_are_on_both() {
        let mut t = Two::new();
        let a = write(&t.pc, "Computer", "one #work");
        let b = write(&t.phone, "Phone", "two");
        t.meet(50);
        assert_eq!(t.same().len(), 2);
        body(&t.pc, &a, "one more");
        body(&t.phone, &b, "two more");
        t.meet(50);
        assert_eq!((text(&t.phone, &a), text(&t.pc, &b)), ("one more".into(), "two more".into()));
        t.same();
        // Nothing to do: one list and no more.
        assert_eq!(t.meet(50), 1);
        // The search finds what came.
        let q = store::ListQuery { q: Some("more".into()), ..Default::default() };
        assert_eq!(store::list(&t.phone, U, &q).unwrap().len(), 2);
    }

    #[test]
    fn one_note_changed_on_both_sides_keeps_both_changes() {
        let mut t = Two::new();
        let a = write(&t.pc, "Shopping", "- [ ] milk\n- [ ] bread\n- [ ] eggs\nend");
        t.meet(50);
        body(&t.pc, &a, "- [x] milk\n- [ ] bread\n- [ ] eggs\nend");
        body(&t.phone, &a, "- [ ] milk\n- [ ] bread\n- [ ] eggs\n- [ ] salt\nend");
        store::update(&t.pc, U, &a, Patch { pinned: Some(true), ..Default::default() }).unwrap();
        t.meet(50);
        assert_eq!(t.same(), [("Shopping".into(), "- [x] milk\n- [ ] bread\n- [ ] eggs\n- [ ] salt\nend".into())]);
        assert!(store::get(&t.phone, U, &a).unwrap().unwrap().pinned);
        // The same line: the older text becomes a note of its own.
        body(&t.pc, &a, "mine");
        body(&t.phone, &a, "theirs");
        t.meet(50);
        assert_eq!(t.same(), [("Shopping".into(), "theirs".into()), ("Shopping (2)".into(), "mine".into())]);
    }

    #[test]
    fn deleted_is_deleted_on_both_and_a_lost_copy_deletes_nothing() {
        let mut t = Two::new();
        let ids: Vec<String> = (0..4).map(|i| write(&t.pc, &format!("n{i}"), "x")).collect();
        t.meet(50);
        store::trash(&t.phone, U, &ids[0]).unwrap();
        t.meet(50);
        assert!(store::get(&t.pc, U, &ids[0]).unwrap().unwrap().trashed_at.is_some());
        store::purge(&t.phone, U, &ids[0]).unwrap();
        // Deleted without the trash, on either side: it goes to the other's trash.
        store::purge(&t.phone, U, &ids[1]).unwrap();
        // Thrown away here, written on there: it stays.
        store::trash(&t.pc, U, &ids[2]).unwrap();
        body(&t.phone, &ids[2], "still wanted");
        t.meet(50);
        assert!(store::get(&t.pc, U, &ids[0]).unwrap().is_none());
        assert!(store::get(&t.pc, U, &ids[1]).unwrap().unwrap().trashed_at.is_some());
        assert_eq!(t.same().len(), 2);
        // The app was installed again: its empty copy is filled, not obeyed.
        let (new, f) = test_db(true);
        t.phone = new;
        t.files.push(f);
        t.meet(50);
        assert_eq!(t.same().len(), 2);
    }

    #[test]
    fn broken_off_anywhere_it_ends_the_same() {
        for cut in 1..14 {
            let mut t = Two::new();
            let a = write(&t.pc, "a", "1\n2\n3\n4\n5");
            write(&t.pc, "big", &"long line\n".repeat(80_000));
            write(&t.phone, "big too", &"another line\n".repeat(80_000));
            t.meet(cut);
            body(&t.phone, &write(&t.phone, "b", "b"), "bb");
            body(&t.pc, &a, "one\n2\n3\n4\n5");
            if store::get(&t.phone, U, &a).unwrap().is_some() {
                body(&t.phone, &a, "1\n2\n3\n4\nfive");
            }
            t.meet(cut);
            assert!(t.meet(200) < 200);
            let all = t.same();
            assert_eq!(all.len(), 4, "{cut}");
            assert!(all[0].1.starts_with("one\n2\n3\n4\n"), "{cut}: {}", all[0].1);
        }
    }

    #[test]
    fn pictures_go_with_their_notes() {
        let mut t = Two::new();
        let (a, b) = (write(&t.pc, "a", "x"), write(&t.phone, "b", "y"));
        let big: Vec<u8> = (0..700_000u32).map(|i| (i * 7 / 3) as u8).collect();
        let id = |v: Json| v["attachment_id"].as_str().unwrap().to_string();
        let p = id(store::add_attachment(&t.pc, U, &a, "p.png", "image/png", big.clone()).unwrap());
        let q = id(store::add_attachment(&t.phone, U, &b, "q.jpg", "image/jpeg", vec![1, 2, 3]).unwrap());
        // Broken off half way through the picture.
        t.meet(9);
        assert!(t.meet(200) < 200);
        assert_eq!(store::get_attachment(&t.phone, U, &p).unwrap(), ("image/png".into(), "p.png".into(), big));
        assert_eq!(store::get_attachment(&t.pc, U, &q).unwrap().2, [1, 2, 3]);
        t.same();
    }

    #[test]
    fn a_change_during_the_round_is_not_lost() {
        let mut t = Two::new();
        let a = write(&t.pc, "a", "1\n2\n3");
        t.meet(50);
        body(&t.pc, &a, "one\n2\n3");
        let list = t.near.start().unwrap();
        let had = t.far.hear(&t.phone, U, &list).unwrap().0.unwrap();
        body(&t.phone, &a, "1\n2\nthree");
        assert!(t.near.start().is_none());
        let mut m = t.near.hear(&t.pc, U, &had).unwrap().say;
        while let Some(v) = m {
            let r = t.far.hear(&t.phone, U, &v).unwrap().0.unwrap();
            m = t.near.hear(&t.pc, U, &r).unwrap().say;
        }
        assert_eq!(t.same(), [("a".into(), "one\n2\nthree".into())]);
    }

    #[test]
    fn what_is_not_a_note_is_refused() {
        let t = Two::new();
        let mut far = Far::default();
        for bad in [json!({"note": {"id": "../x", "title": "", "body": ""}}), json!({"note": 3}), json!({"gone": 7}), json!(null)] {
            let (_, changed) = far.hear(&t.phone, U, &json!({"do": "put", "notes": [bad]})).unwrap();
            assert!(!changed);
        }
        let mut near = Near::default();
        near.start();
        near.hear(&t.pc, U, &json!({"is": "list", "notes": {"../../x": "h", "a": 4}, "pictures": []})).unwrap();
        // A note nobody asked for.
        near.hear(&t.pc, U, &json!({"is": "notes", "notes": [{"id": "zz", "title": "t", "body": "b", "extra": [], "color": "", "pinned": false, "archived": false, "created": "2026-01-01T00:00:00.000Z", "updated": "2026-01-01T00:00:00.000Z"}]})).unwrap();
        assert!(all(&t.pc, U).unwrap().is_empty());
    }
}
