//! One computer's side: what it keeps, and what it says and takes when it meets another
//! one of its group. No network here: bytes go in and out, and the caller carries them.
//!
//! An exchange is the same on both sides, and all of it is safe to repeat:
//!
//! 1. [`Store::hello`]: the group's statements. After [`Store::take_hello`] both know who
//!    is in; one that is not gets nothing more.
//! 2. [`Store::offer`]: the group's key in an envelope, what is shared here, and the
//!    digest of every document of that.
//! 3. [`Store::blobs`]: the documents that differ, sealed. [`Store::take`] merges them and
//!    writes the files, in one go with a look at what changed here meanwhile.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::clock::Clock;
use crate::crypto::{decode, encode, random, Blob, Head, Identity, Refused, BLOB_MAX};
use crate::doc::{Doc, DocId, Val};
use crate::group::{Envelope, Group, Op};
use crate::id::{Id, Short};
use crate::items::{self, Docs, Places, Touched, COMPUTERS, THERE};
use crate::pair::Card;

/// The most bytes of each message, checked before they are read.
pub const HELLO_MAX: usize = 256 * 1024;
pub const OFFER_MAX: usize = 128 * 1024;
pub const SEALED_MAX: usize = BLOB_MAX + 1024;
/// The most documents one exchange carries, and the bytes of them all.
pub const BLOBS_MAX: usize = 256;
pub const TOTAL_MAX: usize = 8 * 1024 * 1024;
/// Replaced values kept.
const PAST_MAX: usize = 100;
/// Computers still to be told that they are out, or that this one left.
const UNTOLD_MAX: usize = 32;
const VERSION: u8 = 1;

/// Values that gave way to another computer's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub n: u64,
    pub at: u64,
    pub from: Id,
    pub doc: DocId,
    pub values: Vec<(String, Val)>,
    pub gone: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct State {
    group: Group,
    docs: Docs,
    clock: Clock,
    /// The number of the last sealed copy; none is used twice.
    copies: u64,
    /// The name each document travels under.
    slots: BTreeMap<DocId, Short>,
    /// The last copy taken of each author's documents.
    seen: BTreeMap<(Id, Short), u64>,
    past: Vec<Kept>,
    /// The last whole exchange with each (ms).
    met: BTreeMap<Id, u64>,
    /// Who is out by a word from here, or was left behind, and has not heard: the signed
    /// statements that say so. They stay when this computer goes to another group.
    untold: Vec<(Id, Vec<Op>)>,
}

impl State {
    fn new(who: &Identity) -> State {
        State { group: Group::found(who), docs: Docs::new(), clock: Clock::default(), copies: 0, slots: BTreeMap::new(), seen: BTreeMap::new(), past: Vec::new(), met: BTreeMap::new(), untold: Vec::new() }
    }
}

pub struct Store {
    dir: PathBuf,
    places: Places,
    who: Identity,
    state: State,
}

#[derive(Serialize, Deserialize)]
struct Hello {
    v: u8,
    ops: Vec<Op>,
}

/// What the other one shares and has.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Offer {
    envelope: Option<Envelope>,
    pub items: BTreeSet<String>,
    have: Vec<(DocId, Id)>,
    /// The latest copy of ours it has seen: ours go on from there, also after this
    /// computer was put back to an old state.
    heard: u64,
}

/// What came of taking documents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Taken {
    /// Something is new here, and may be to the others.
    pub changed: bool,
    pub touched: Touched,
}

/// What a computer says of itself to its group.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    pub name: String,
    pub items: Vec<String>,
    /// Where it was last: `ip:port`, and the relay it uses.
    pub addrs: Vec<String>,
    pub relay: String,
}

fn seed_of(path: &Path) -> Option<Zeroizing<[u8; 32]>> {
    let b = Zeroizing::new(std::fs::read(path).ok()?);
    Some(Zeroizing::new(b.as_slice().try_into().ok()?))
}

impl Store {
    /// Opens what is in `dir`, or starts anew: with a key of its own and a group of one.
    pub fn open(dir: &Path, config: &Path) -> std::io::Result<Store> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        let places = Places { config: config.into(), deleted: dir.join("deleted-themes") };
        let who = seed_of(&dir.join("key")).map(|s| Identity::from_seed(&s));
        let state = std::fs::read(dir.join("state")).ok().map(Zeroizing::new);
        let (who, known) = match who {
            Some(w) => (w, state.as_ref().and_then(|b| b.split_first()).filter(|(v, _)| **v == VERSION).and_then(|(_, b)| decode::<State>(b).ok())),
            None => (Identity::new(), None),
        };
        if known.is_none() && state.is_some() {
            // Not understood: kept beside, not thrown away.
            std::fs::rename(dir.join("state"), dir.join("state.old"))?;
        }
        let fresh = known.is_none();
        let state = known.unwrap_or_else(|| State::new(&who));
        let s = Store { dir: dir.into(), places, who, state };
        if fresh {
            items::write(&s.dir.join("key"), &*s.who.seed(), 0o600)?;
            s.save()?;
        }
        Ok(s)
    }

    fn save(&self) -> std::io::Result<()> {
        let mut b = Zeroizing::new(vec![VERSION]);
        b.extend_from_slice(&Zeroizing::new(encode(&self.state)));
        items::write(&self.dir.join("state"), &b, 0o600)
    }

    /// Saves, or says so: what is in memory stays good, and the next save has it too.
    fn keep(&self) {
        if let Err(e) = self.save() {
            eprintln!("lite-sync: {}: {e}", self.dir.display());
        }
    }

    pub fn who(&self) -> &Identity {
        &self.who
    }

    pub fn id(&self) -> Id {
        self.who.id()
    }

    pub fn group(&self) -> &Group {
        &self.state.group
    }

    pub fn is_member(&self, id: &Id) -> bool {
        self.state.group.has(id)
    }

    pub fn was_removed(&self, id: &Id) -> bool {
        self.state.group.roster().removed.contains(id)
    }

    /// The other computers of the group.
    pub fn others(&self) -> Vec<Id> {
        self.state.group.roster().members.into_keys().filter(|i| *i != self.id()).collect()
    }

    // ---------- membership ----------

    pub fn card(&self, name: &str) -> Card {
        Card { id: self.id(), box_id: self.who.box_id(), name: name.into(), group: self.state.group.id, others: !self.others().is_empty() }
    }

    pub fn consent(&self, group: &Short) -> Vec<u8> {
        crate::group::consent(&self.who, group)
    }

    /// Lets the computer of `card` in. Returns what it needs to know.
    pub fn admit(&mut self, card: &Card, consent: Vec<u8>) -> Result<Vec<u8>, Refused> {
        if !self.is_member(&card.id) {
            self.state.group.add(&self.who, card.id, card.box_id, consent)?;
        }
        self.state.group.renew();
        let e = self.state.group.envelope(&self.who, &card.id).ok_or(Refused::Stranger)?;
        self.keep();
        Ok(encode(&(self.state.group.id, self.state.group.ops(), e)))
    }

    /// Goes into the group of the computer `host`, leaving its own.
    pub fn join(&mut self, host: &Card, welcome: &[u8]) -> Result<(), Refused> {
        let (id, ops, e): (Short, Vec<Op>, Envelope) = decode(welcome)?;
        if id != host.group || e.by != host.id {
            return Err(Refused::Group);
        }
        let mut g = Group::join(&self.who, id, &ops, &e)?;
        if id == self.state.group.id {
            g.learn(self.state.group.ops())?;
            if !g.has(&self.id()) || !g.has(&host.id) {
                return Err(Refused::Stranger);
            }
        }
        self.state.group = g;
        self.forget_others();
        self.keep();
        Ok(())
    }

    fn forget_others(&mut self) {
        let members = self.state.group.roster().members;
        self.state.met.retain(|id, _| members.contains_key(id));
        self.state.seen.retain(|(id, _), _| members.contains_key(id));
        // Another group is another place: old names for the documents would link the two.
        self.state.slots.clear();
    }

    pub fn remove(&mut self, id: Id, now: u64) {
        self.state.group.remove(&self.who, id);
        self.owe(id);
        self.state.met.remove(&id);
        self.state.seen.retain(|(i, _), _| *i != id);
        self.drop_records(now);
        self.keep();
    }

    /// The names and addresses of computers that are out go too.
    fn drop_records(&mut self, now: u64) {
        let (members, me) = (self.state.group.roster().members, self.id());
        let State { docs, clock, .. } = &mut self.state;
        let Some(d) = docs.get_mut(&DocId::new(COMPUTERS, "")) else { return };
        let old = |k: &str| k.split_once('.').and_then(|(id, _)| id.parse().ok()).is_none_or(|id: Id| !members.contains_key(&id));
        let gone: Vec<String> = d.records.iter().filter(|(k, r)| r.val.is_some() && old(k)).map(|(k, _)| k.clone()).collect();
        for k in gone {
            d.set(&k, None, clock.tick(now, me));
        }
    }

    /// Says to the others that it goes ([`Store::hello`] carries it), before
    /// [`Store::reset`].
    pub fn leave(&mut self) {
        let me = self.id();
        self.state.group.remove(&self.who, me);
        for id in self.others() {
            self.owe(id);
        }
        self.keep();
    }

    fn owe(&mut self, id: Id) {
        let ops = self.state.group.ops().to_vec();
        let u = &mut self.state.untold;
        u.retain(|(i, _)| *i != id);
        u.push((id, ops));
        let extra = u.len().saturating_sub(UNTOLD_MAX);
        u.drain(..extra);
    }

    /// Who is still to be told.
    pub fn untold(&self) -> BTreeSet<Id> {
        self.state.untold.iter().map(|(id, _)| *id).collect()
    }

    /// What to tell `id`, as a [`Store::hello`].
    pub fn farewell(&self, id: &Id) -> Option<Vec<u8>> {
        let (_, ops) = self.state.untold.iter().find(|(i, _)| i == id)?;
        Some(encode(&Hello { v: VERSION, ops: ops.clone() }))
    }

    pub fn told(&mut self, id: &Id) {
        let had = self.state.untold.len();
        self.state.untold.retain(|(i, _)| i != id);
        if self.state.untold.len() != had {
            self.keep();
        }
    }

    /// What the computer of `card` has not heard about its own group, when the two are
    /// about to be paired: that it is out, or that this one left.
    pub fn news_for(&self, card: &Card) -> Option<Vec<Op>> {
        if card.group == self.state.group.id {
            return self.was_removed(&card.id).then(|| self.state.group.ops().to_vec());
        }
        let says = |(id, ops): &&(Id, Vec<Op>)| *id == card.id && ops.first().is_some_and(|o| o.group == card.group);
        self.state.untold.iter().find(says).map(|(_, ops)| ops.clone())
    }

    /// Takes such news. They are signed by the group's members, so it matters not who
    /// brings them. When this computer is out it starts anew.
    pub fn take_news(&mut self, ops: &[Op], now: u64) -> Result<(), Refused> {
        match self.state.group.learn(ops) {
            // Of a group it has left since: nothing to do.
            Err(Refused::Group) => return Ok(()),
            new => {
                if new? {
                    self.drop_records(now);
                }
            }
        }
        if !self.is_member(&self.id()) {
            return self.reset().map_err(|e| {
                eprintln!("lite-sync: {}: {e}", self.dir.display());
                Refused::Stranger
            });
        }
        self.state.group.renew();
        self.keep();
        Ok(())
    }

    /// Starts anew, alone: with a new key, because the old one is out for good. The
    /// settings and their stamps stay, and what can be brought back.
    pub fn reset(&mut self) -> std::io::Result<()> {
        self.who = Identity::new();
        self.state.group = Group::found(&self.who);
        self.state.docs.remove(&DocId::new(COMPUTERS, ""));
        self.state.copies = 0;
        self.forget_others();
        items::write(&self.dir.join("key"), &*self.who.seed(), 0o600)?;
        self.save()
    }

    // ---------- what is here ----------

    /// Looks for changes made on this computer. True when there are some.
    pub fn scan(&mut self, shared: &BTreeSet<String>, now: u64) -> bool {
        let me = self.id();
        self.mend(now);
        let State { docs, clock, .. } = &mut self.state;
        let mut changed = false;
        for item in items::ITEMS.iter().filter(|i| shared.contains(**i)) {
            changed |= !self.places.scan(item, docs, clock, now, me).is_empty();
        }
        if changed {
            self.keep();
        }
        changed
    }

    /// The clock was years ahead, and is right again: what was stamped then is stamped
    /// anew.
    fn mend(&mut self, now: u64) {
        let me = self.id();
        let State { docs, clock, .. } = &mut self.state;
        if clock.mend(now) {
            for d in docs.values_mut() {
                for r in d.records.values_mut().filter(|r| Clock::allows(now, &r.stamp).is_err()) {
                    r.stamp = clock.tick(now, me);
                }
            }
        }
    }

    /// Tells the group about this computer. True when it is news.
    pub fn tell(&mut self, about: &About, now: u64) -> bool {
        let me = self.id();
        let State { docs, clock, .. } = &mut self.state;
        let d = docs.entry(DocId::new(COMPUTERS, "")).or_default();
        let mut changed = false;
        for (k, v) in [("name", about.name.clone()), ("items", about.items.join(",")), ("addrs", about.addrs.join(",")), ("relay", about.relay.clone())] {
            let (k, v) = (format!("{me}.{k}"), Val::Text(v));
            if d.get(&k) != Some(&v) {
                d.set(&k, Some(v), clock.tick(now, me));
                changed = true;
            }
        }
        if changed {
            self.keep();
        }
        changed
    }

    /// What computer `id` said of itself.
    pub fn about(&self, id: &Id) -> About {
        let d = self.state.docs.get(&DocId::new(COMPUTERS, ""));
        let get = |k: &str| d.and_then(|d| d.get(&format!("{id}.{k}"))).and_then(Val::as_text).unwrap_or_default().to_string();
        let list = |k: &str| get(k).split(',').filter(|s| !s.is_empty()).take(16).map(String::from).collect();
        About { name: crate::config::clean_name(&get("name")), items: list("items"), addrs: list("addrs"), relay: get("relay") }
    }

    pub fn met(&self, id: &Id) -> u64 {
        self.state.met.get(id).copied().unwrap_or(0)
    }

    pub fn meeting_done(&mut self, id: Id, now: u64) {
        self.state.met.insert(id, now);
        self.keep();
    }

    // ---------- an exchange ----------

    pub fn hello(&self) -> Vec<u8> {
        encode(&Hello { v: VERSION, ops: self.state.group.ops().to_vec() })
    }

    /// Takes the statements `peer` knows. An error: one of the two is not in the group
    /// (any more), and there is nothing to say to each other.
    pub fn take_hello(&mut self, peer: &Id, b: &[u8], now: u64) -> Result<(), Refused> {
        if !self.is_member(peer) {
            return Err(Refused::Stranger);
        }
        let h: Hello = decode(b)?;
        if h.v != VERSION {
            return Err(Refused::Malformed);
        }
        if self.state.group.learn(&h.ops)? {
            self.drop_records(now);
            self.keep();
        }
        if !self.is_member(&self.id()) {
            return Err(Refused::Group);
        }
        if !self.is_member(peer) {
            return Err(Refused::Stranger);
        }
        if self.state.group.renew() {
            self.keep();
        }
        Ok(())
    }

    fn shared<'a>(&'a self, shared: &'a BTreeSet<String>) -> impl Iterator<Item = (&'a DocId, &'a Doc)> {
        self.state.docs.iter().filter(|(id, d)| (id.item == COMPUTERS || shared.contains(&id.item)) && !d.records.is_empty())
    }

    pub fn offer(&self, peer: &Id, shared: &BTreeSet<String>) -> Vec<u8> {
        let heard = self.state.seen.iter().filter(|((id, _), _)| id == peer).map(|(_, c)| *c).max().unwrap_or(0);
        let have = self.shared(shared).map(|(id, d)| (id.clone(), d.digest())).collect();
        encode(&Offer { envelope: self.state.group.envelope(&self.who, peer), items: shared.clone(), have, heard })
    }

    pub fn take_offer(&mut self, peer: &Id, b: &[u8]) -> Result<Offer, Refused> {
        let mut o: Offer = decode(b)?;
        if !self.is_member(peer) {
            return Err(Refused::Stranger);
        }
        if let Some(e) = o.envelope.take() {
            if e.by != *peer {
                return Err(Refused::Stranger);
            }
            if self.state.group.take(&self.who, &e)? {
                self.keep();
            }
        }
        if o.heard > self.state.copies && o.heard < u64::MAX / 2 {
            self.state.copies = o.heard;
        }
        Ok(o)
    }

    /// The documents the other one lacks or has otherwise, sealed.
    pub fn blobs(&mut self, offer: &Offer, shared: &BTreeSet<String>) -> Vec<Vec<u8>> {
        let theirs: BTreeMap<&DocId, &Id> = offer.have.iter().map(|(id, d)| (id, d)).collect();
        let both: BTreeSet<String> = shared.intersection(&offer.items).cloned().collect();
        let send: Vec<(DocId, Zeroizing<Vec<u8>>)> = self
            .shared(&both)
            .filter(|(id, d)| theirs.get(id) != Some(&&d.digest()))
            .map(|(id, d)| (id.clone(), Zeroizing::new(encode(&(id, d)))))
            .take(BLOBS_MAX)
            .collect();
        let Some((key, secret)) = self.state.group.key().map(|k| (k.id, Zeroizing::new(*k.secret()))) else { return Vec::new() };
        let (group, author) = (self.state.group.id, self.id());
        let mut out = Vec::new();
        let mut total = 0;
        for (id, data) in send {
            self.state.copies += 1;
            let slot = *self.state.slots.entry(id).or_insert_with(|| Short(random()));
            let b = encode(&Blob::seal(&self.who, &secret, Head { v: 1, group, key, author, slot, copy: self.state.copies }, &data));
            total += b.len();
            if b.len() <= SEALED_MAX && total <= TOTAL_MAX {
                out.push(b);
            }
        }
        if !out.is_empty() {
            // Before they go: a number must not be used again.
            if let Err(e) = self.save() {
                eprintln!("lite-sync: {}: {e}", self.dir.display());
                return Vec::new();
            }
        }
        out
    }

    /// Opens a document of the group, whoever brought it.
    fn unseal(&self, b: &[u8]) -> Result<(Head, DocId, Doc), Refused> {
        if b.len() > SEALED_MAX {
            return Err(Refused::Malformed);
        }
        let blob: Blob = decode(b)?;
        if blob.head.group != self.state.group.id {
            return Err(Refused::Group);
        }
        if blob.head.author == self.id() || !self.is_member(&blob.head.author) {
            return Err(Refused::Stranger);
        }
        if self.state.seen.get(&(blob.head.author, blob.head.slot)).is_some_and(|c| blob.head.copy <= *c) {
            return Err(Refused::Replayed);
        }
        let key = self.state.group.key_named(&blob.head.key).ok_or(Refused::NoKey)?;
        let (id, doc): (DocId, Doc) = decode(&blob.open(key.secret())?)?;
        if !items::is_doc(&id) {
            return Err(Refused::Malformed);
        }
        Ok((blob.head, id, doc))
    }

    /// Takes documents, all or none: merges them with what is here now, and writes the
    /// files. One that is old news is passed over.
    pub fn take(&mut self, blobs: &[Vec<u8>], shared: &BTreeSet<String>, now: u64) -> Result<Taken, Refused> {
        let mut news = Vec::new();
        for b in blobs {
            match self.unseal(b) {
                Ok((h, id, d)) => {
                    d.check(now)?;
                    news.push((h, id, d));
                }
                Err(Refused::Replayed) => {}
                Err(e) => return Err(e),
            }
        }
        if news.is_empty() {
            return Ok(Taken::default());
        }
        // From here to the files nothing waits: a change made here a moment ago is seen
        // first, and what is written is what the documents say.
        self.scan(shared, now);
        let before = self.state.clone();
        let mut out = Taken::default();
        for (h, id, d) in news {
            let slots = self.state.seen.keys().filter(|(a, _)| *a == h.author).count();
            if slots >= 2 * BLOBS_MAX {
                self.state.seen.retain(|(a, _), _| *a != h.author);
            }
            self.state.seen.insert((h.author, h.slot), h.copy);
            if id.item == COMPUTERS || shared.contains(&id.item) {
                out.changed |= self.merge(&id, &d, now);
            }
        }
        for item in items::ITEMS.iter().filter(|i| shared.contains(**i)) {
            match self.places.apply(item, &self.state.docs) {
                Ok(t) => {
                    out.touched.settings |= t.settings;
                    out.touched.input |= t.input;
                    out.touched.language |= t.language;
                    out.touched.themes |= t.themes;
                }
                Err(e) => {
                    // Not written: not taken either, or the old files would look like a
                    // change made here.
                    eprintln!("lite-sync: {}: {e}", self.places.config.display());
                    self.state = before;
                    return Err(Refused::Malformed);
                }
            }
        }
        self.drop_records(now);
        self.keep();
        Ok(out)
    }

    fn merge(&mut self, id: &DocId, d: &Doc, now: u64) -> bool {
        let State { docs, clock, .. } = &mut self.state;
        if !docs.contains_key(id) && docs.len() >= BLOBS_MAX {
            return false;
        }
        let mine = docs.entry(id.clone()).or_default();
        let was = mine.records.contains_key(THERE) && items::there(mine);
        let changes = mine.merge(d, clock, |k, v| items::wanted(id, k, v));
        let gone = was && !items::there(mine);
        if id.item != COMPUTERS {
            let from = changes.iter().map(|c| c.by).next();
            let values: Vec<(String, Val)> = changes.iter().filter(|c| c.key != THERE).filter_map(|c| Some((c.key.clone(), c.old.clone()??))).collect();
            if let Some(from) = from.filter(|_| gone || !values.is_empty()) {
                self.keep_past(Kept { n: 0, at: now, from, doc: id.clone(), values, gone });
            }
        }
        !changes.is_empty()
    }

    /// Changes that come one after the other (somebody trying colors) are one.
    fn keep_past(&mut self, mut k: Kept) {
        let past = &mut self.state.past;
        if let Some(last) = past.last_mut().filter(|l| l.from == k.from && l.doc == k.doc && l.gone == k.gone && k.at.saturating_sub(l.at) < 120_000) {
            last.at = k.at;
            for (key, v) in k.values {
                if !last.values.iter().any(|(o, _)| *o == key) {
                    last.values.push((key, v));
                }
            }
            return;
        }
        k.n = past.last().map_or(0, |l| l.n) + 1;
        past.push(k);
        let extra = past.len().saturating_sub(PAST_MAX);
        past.drain(..extra);
    }

    pub fn past(&self) -> &[Kept] {
        &self.state.past
    }

    /// Brings back the values of [`Kept`] number `n`: a change made here, now.
    pub fn undo(&mut self, n: u64, now: u64) -> Option<Touched> {
        let i = self.state.past.iter().position(|k| k.n == n)?;
        let k = self.state.past[i].clone();
        self.scan(&[k.doc.item.clone()].into(), now);
        let me = self.id();
        let State { docs, clock, .. } = &mut self.state;
        let d = docs.entry(k.doc.clone()).or_default();
        if k.gone {
            d.set(THERE, Some(Val::Flag(true)), clock.tick(now, me));
        }
        for (key, v) in &k.values {
            d.set(key, Some(v.clone()), clock.tick(now, me));
        }
        let t = self.places.apply(&k.doc.item, &self.state.docs).ok()?;
        self.state.past.remove(i);
        self.keep();
        Some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pair::Card;

    const NOW: u64 = 1_900_000_000_000;

    struct Pc {
        s: Store,
        dir: tempfile::TempDir,
        on: BTreeSet<String>,
    }

    fn pc() -> Pc {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("lite/themes")).unwrap();
        let s = Store::open(&dir.path().join("sync"), &dir.path().join("lite")).unwrap();
        Pc { s, dir, on: ["settings".to_string(), "themes".to_string()].into() }
    }

    impl Pc {
        fn put(&self, name: &str, t: &str) {
            std::fs::write(self.dir.path().join("lite").join(name), t).unwrap();
        }
        fn text(&self, name: &str) -> String {
            std::fs::read_to_string(self.dir.path().join("lite").join(name)).unwrap_or_default()
        }
        fn open_again(&mut self) {
            self.s = Store::open(&self.dir.path().join("sync"), &self.dir.path().join("lite")).unwrap();
        }
        fn card(&self) -> Card {
            self.s.card("x")
        }
    }

    fn pair(a: &mut Pc, b: &mut Pc) {
        let (host, consent) = (a.card(), b.s.consent(&a.s.group().id));
        let w = a.s.admit(&b.card(), consent).unwrap();
        b.s.join(&host, &w).unwrap();
    }

    /// One whole exchange; returns every byte of the sealed documents.
    fn meet(a: &mut Pc, b: &mut Pc, now: u64) -> Result<(Taken, Taken, Vec<Vec<u8>>), Refused> {
        let (ia, ib) = (a.s.id(), b.s.id());
        a.s.scan(&a.on, now);
        b.s.scan(&b.on, now);
        let (ha, hb) = (a.s.hello(), b.s.hello());
        b.s.take_hello(&ia, &ha, now)?;
        a.s.take_hello(&ib, &hb, now)?;
        let (oa, ob) = (a.s.offer(&ib, &a.on), b.s.offer(&ia, &b.on));
        let (oa, ob) = (b.s.take_offer(&ia, &oa)?, a.s.take_offer(&ib, &ob)?);
        let (ba, bb) = (a.s.blobs(&ob, &a.on), b.s.blobs(&oa, &b.on));
        let ta = a.s.take(&bb, &a.on, now)?;
        let tb = b.s.take(&ba, &b.on, now)?;
        Ok((ta, tb, ba.into_iter().chain(bb).collect()))
    }

    #[test]
    fn two_computers_keep_both_changes_and_the_other_value() {
        let (mut a, mut b) = (pc(), pc());
        a.put("settings.conf", "dock=0\n");
        b.put("settings.conf", "window_menu=single\n");
        pair(&mut a, &mut b);
        let (ta, tb, _) = meet(&mut a, &mut b, NOW).unwrap();
        assert!(ta.touched.settings && tb.touched.settings);
        for p in [&a, &b] {
            assert!(p.text("settings.conf").contains("dock=0") && p.text("settings.conf").contains("window_menu=single"));
        }
        // Nothing left to say, and nothing bounces.
        let (ta, tb, sent) = meet(&mut a, &mut b, NOW + 1).unwrap();
        assert!(!ta.changed && !tb.changed && sent.is_empty());
        // The same setting on both while apart: the later one, and a can have its own back.
        a.put("settings.conf", "dock=0\nwindow_menu=single\ngap=4\n");
        a.s.scan(&a.on, NOW + 10);
        b.put("settings.conf", "dock=0\nwindow_menu=single\ngap=9\n");
        b.s.scan(&b.on, NOW + 20);
        a.open_again();
        meet(&mut a, &mut b, NOW + 30).unwrap();
        assert!(a.text("settings.conf").contains("gap=9") && b.text("settings.conf").contains("gap=9"));
        let k = a.s.past().last().unwrap().clone();
        assert_eq!((k.from, &k.values[..]), (b.s.id(), &[("gap".to_string(), Val::text("4"))][..]));
        assert!(b.s.past().is_empty());
        a.s.undo(k.n, NOW + 40).unwrap();
        meet(&mut b, &mut a, NOW + 50).unwrap();
        assert!(b.text("settings.conf").contains("gap=4") && a.s.past().is_empty());
    }

    #[test]
    fn only_what_both_share_travels() {
        let (mut a, mut b) = (pc(), pc());
        a.put("settings.conf", "dock=0\n");
        a.put("theme.json", r#"{"extends":"light"}"#);
        pair(&mut a, &mut b);
        b.on.remove("settings");
        a.on.remove("themes");
        meet(&mut a, &mut b, NOW).unwrap();
        assert_eq!((b.text("settings.conf"), b.text("theme.json")), (String::new(), String::new()));
        // One that sends what is not shared here (it should not) changes nothing.
        let mut o = b.s.take_offer(&a.s.id(), &a.s.offer(&b.s.id(), &a.on)).unwrap();
        o.items = ["settings".to_string()].into();
        let (ia, all) = (a.s.id(), ["settings".to_string()].into());
        let ob = b.s.offer(&ia, &all);
        let ob = a.s.take_offer(&b.s.id(), &ob).unwrap();
        let blobs = a.s.blobs(&ob, &a.on);
        assert!(!blobs.is_empty());
        assert!(!b.s.take(&blobs, &b.on, NOW).unwrap().touched.settings);
        assert_eq!(b.text("settings.conf"), "");
    }

    #[test]
    fn a_deleted_theme_goes_everywhere_and_comes_back_when_asked() {
        let (mut a, mut b) = (pc(), pc());
        a.put("themes/x.json", r#"{"name":"X","style":{"radius":3}}"#);
        pair(&mut a, &mut b);
        meet(&mut a, &mut b, NOW).unwrap();
        assert!(b.text("themes/x.json").contains("3"));
        std::fs::remove_file(a.dir.path().join("lite/themes/x.json")).unwrap();
        meet(&mut a, &mut b, NOW + 5).unwrap();
        assert_eq!(b.text("themes/x.json"), "");
        let k = b.s.past().last().unwrap().clone();
        assert!(k.gone);
        assert!(b.s.undo(k.n, NOW + 9).unwrap().themes);
        meet(&mut a, &mut b, NOW + 10).unwrap();
        assert!(a.text("themes/x.json").contains("3") && b.text("themes/x.json").contains("3"));
    }

    #[test]
    fn a_middleman_reads_nothing_and_cannot_change_repeat_or_swap() {
        let (mut a, mut b) = (pc(), pc());
        a.put("theme.json", r##"{"extends":"light","palette":{"accent":"#c0ffee"}}"##);
        pair(&mut a, &mut b);
        a.s.scan(&a.on, NOW);
        let ob = b.s.offer(&a.s.id(), &b.on);
        let o = a.s.take_offer(&b.s.id(), &ob).unwrap();
        let first = a.s.blobs(&o, &a.on);
        a.put("theme.json", r##"{"extends":"light","palette":{"accent":"#decade"}}"##);
        a.s.scan(&a.on, NOW + 1);
        let second = a.s.blobs(&o, &a.on);
        for blob in first.iter().chain(&second) {
            for word in ["c0ffee", "decade", "palette", "accent", "extends", "themes"] {
                assert!(!blob.windows(word.len()).any(|w| w == word.as_bytes()), "{word}");
            }
            let mut bad = blob.clone();
            let at = bad.len() / 2;
            bad[at] ^= 1;
            assert!(b.s.take(&[bad], &b.on, NOW).is_err());
            assert_eq!(b.text("theme.json"), "", "refused: nothing is written");
        }
        // The later first: the earlier one is refused, and so is a second time.
        assert!(b.s.take(&second, &b.on, NOW + 2).unwrap().touched.themes);
        for old in [&first, &second] {
            assert_eq!(b.s.unseal(&old[0]).map(|_| ()), Err(Refused::Replayed));
            assert_eq!(b.s.take(old, &b.on, NOW + 3).unwrap(), Taken::default());
        }
        b.open_again();
        assert_eq!(b.s.unseal(&first[0]).map(|_| ()), Err(Refused::Replayed), "also after a restart");
        assert!(b.text("theme.json").contains("decade"));
        // Its own document sent back to a, and one for a stranger.
        assert_eq!(a.s.unseal(&second[0]).map(|_| ()), Err(Refused::Stranger));
        assert_eq!(pc().s.unseal(&second[0]).map(|_| ()), Err(Refused::Group));
    }

    #[test]
    fn a_clock_far_ahead_does_not_win_for_ever() {
        let (mut a, mut b) = (pc(), pc());
        pair(&mut a, &mut b);
        a.put("settings.conf", "gap=1\n");
        meet(&mut a, &mut b, NOW).unwrap();
        // b thinks it is ten years later: refused, and a's settings stay.
        b.put("settings.conf", "gap=30\n");
        b.s.scan(&b.on, NOW + 315_360_000_000);
        let ob = a.s.offer(&b.s.id(), &a.on);
        let o = b.s.take_offer(&a.s.id(), &ob).unwrap();
        let blobs = b.s.blobs(&o, &b.on);
        assert_eq!(a.s.take(&blobs, &a.on, NOW + 1), Err(Refused::Clock));
        assert_eq!(a.text("settings.conf"), "gap=1\n");
        // Its clock is right again: the change comes, as one made now.
        meet(&mut a, &mut b, NOW + 2).unwrap();
        assert!(a.text("settings.conf").contains("gap=30"));
        // Twenty hours ahead: it is taken, and what a changes after that still wins.
        b.put("settings.conf", "gap=20\n");
        b.s.scan(&b.on, NOW + 72_000_000);
        meet(&mut a, &mut b, NOW + 3).unwrap();
        assert!(a.text("settings.conf").contains("gap=20"));
        a.put("settings.conf", "gap=2\n");
        meet(&mut a, &mut b, NOW + 4).unwrap();
        assert!(b.text("settings.conf").contains("gap=2\n"));
    }

    #[test]
    fn a_removed_computer_gets_nothing_and_reads_nothing_later() {
        let (mut a, mut b, mut c) = (pc(), pc(), pc());
        pair(&mut a, &mut b);
        pair(&mut a, &mut c);
        meet(&mut a, &mut b, NOW).unwrap();
        a.s.tell(&About { name: "A".into(), ..Default::default() }, NOW);
        c.s.tell(&About { name: "C".into(), ..Default::default() }, NOW);
        meet(&mut a, &mut c, NOW).unwrap();
        assert_eq!(a.s.about(&c.s.id()).name, "C");
        let idc = c.s.id();
        a.s.remove(idc, NOW + 1);
        assert!(a.s.about(&idc).name.is_empty() && a.s.was_removed(&idc));
        assert!(matches!(meet(&mut a, &mut c, NOW + 2), Err(_)));
        // What a and b say to each other afterwards, listened to by c.
        a.put("settings.conf", "dock=0\n");
        let (_, _, sent) = meet(&mut a, &mut b, NOW + 3).unwrap();
        assert!(b.text("settings.conf").contains("dock=0") && !sent.is_empty());
        for blob in &sent {
            assert_eq!(c.s.unseal(blob).map(|_| ()), Err(Refused::NoKey));
        }
        // b heard of it from a, and refuses c too; c learns that it is out.
        assert!(!b.s.is_member(&idc));
        let hb = b.s.hello();
        assert_eq!(c.s.take_hello(&b.s.id(), &hb, NOW), Err(Refused::Group));
        // Anew, it can be paired again.
        c.s.reset().unwrap();
        assert_ne!(c.s.id(), idc);
        pair(&mut b, &mut c);
        meet(&mut b, &mut c, NOW + 9).unwrap();
        assert!(c.text("settings.conf").contains("dock=0"));
        // a hears of it from b.
        assert!(!a.s.is_member(&c.s.id()));
        meet(&mut a, &mut b, NOW + 10).unwrap();
        meet(&mut a, &mut c, NOW + 11).unwrap();
    }

    #[test]
    fn who_was_not_told_hears_it_when_paired_again() {
        let (mut a, mut b, mut c) = (pc(), pc(), pc());
        pair(&mut a, &mut b);
        let (ida, idb, g) = (a.s.id(), b.s.id(), a.s.group().id);
        a.s.remove(idb, NOW);
        a.open_again();
        assert!(a.s.untold().contains(&idb) && a.s.news_for(&b.card()).is_some());
        assert!(a.s.news_for(&c.card()).is_none() && b.s.news_for(&a.card()).is_none());
        // Also after a went into another group.
        let (host, consent) = (c.card(), a.s.consent(&c.s.group().id));
        let w = c.s.admit(&a.card(), consent).unwrap();
        a.s.join(&host, &w).unwrap();
        assert_ne!(a.s.group().id, g);
        // Told as at any meeting.
        assert!(b.s.is_member(&idb));
        let words = a.s.farewell(&idb).unwrap();
        // Not by somebody else's word, though it is the other's friend.
        assert!(b.s.take_news(c.s.group().ops(), NOW).is_ok() && b.s.id() == idb);
        assert!(c.s.farewell(&idb).is_none());
        let news = a.s.news_for(&b.card()).unwrap();
        let mut forged = news.clone();
        if let Some(o) = forged.last_mut() {
            o.by = c.s.id();
        }
        assert!(b.s.take_news(&forged, NOW).is_err() && b.s.id() == idb && b.s.is_member(&ida));
        b.s.take_news(&news, NOW).unwrap();
        assert!(b.s.id() != idb && b.s.others().is_empty());
        // What it was told before does not count for the new one.
        assert_eq!(b.s.take_hello(&ida, &words, NOW), Err(Refused::Stranger));
        a.s.told(&idb);
        assert!(a.s.untold().is_empty() && a.s.farewell(&idb).is_none());
        pair(&mut a, &mut b);
        meet(&mut a, &mut b, NOW + 1).unwrap();
        // One that leaves: who stays hears of it, and is alone but the same.
        let idb = b.s.id();
        assert!(!a.s.group().left(&a.s.id()));
        a.s.leave();
        assert!(a.s.group().left(&a.s.id()));
        a.s.reset().unwrap();
        assert_eq!(b.s.others().len(), 2);
        b.s.take_news(&a.s.news_for(&b.card()).unwrap(), NOW).unwrap();
        assert_eq!((b.s.id(), b.s.others()), (idb, vec![c.s.id()]));
    }

    #[test]
    fn a_paired_computer_cannot_send_odd_things() {
        let (mut a, mut b) = (pc(), pc());
        b.put("settings.conf", "dock=1\n");
        pair(&mut a, &mut b);
        meet(&mut a, &mut b, NOW).unwrap();
        // a is in the group, has its key, and means harm.
        let k = a.s.group().key().unwrap();
        let (key, secret) = (k.id, *k.secret());
        let seal = |data: &[u8], copy| {
            let head = Head { v: 1, group: a.s.group().id, key, author: a.s.id(), slot: Short([7; 16]), copy };
            encode(&Blob::seal(a.s.who(), &secret, head, data))
        };
        let doc = |k: &str, v: Val, at: u64| {
            let mut d = Doc::default();
            d.set(k, Some(v), crate::clock::Stamp { at, count: 0, by: a.s.id() });
            d
        };
        for (item, name) in [("themes", "../../../.bashrc"), ("themes", "/etc/x"), ("settings", "ai.json"), ("ai", "")] {
            assert_eq!(b.s.take(&[seal(&encode(&(DocId::new(item, name), doc("name", Val::text("x"), NOW))), 1_000)], &b.on, NOW), Err(Refused::Malformed));
        }
        // Keys that do not travel are passed over; a line break or a far future refuse it all.
        let s = DocId::new("settings", "");
        b.s.take(&[seal(&encode(&(&s, doc("lock_after", Val::text("0"), NOW + 1))), 2_000)], &b.on, NOW).unwrap();
        assert!(b.s.take(&[seal(&encode(&(&s, doc("gap", Val::text("1\nlock_after=0"), NOW))), 2_001)], &b.on, NOW).is_err());
        assert_eq!(b.s.take(&[seal(&encode(&(&s, doc("dock", Val::text("0"), u64::MAX))), 2_002)], &b.on, NOW), Err(Refused::Clock));
        assert!(b.s.take(&[seal(&[0xff; 4000], 2_003)], &b.on, NOW).is_err());
        assert!(b.s.take(&[vec![0; SEALED_MAX + 1]], &b.on, NOW).is_err());
        assert_eq!(b.text("settings.conf"), "dock=1\n");
        // More themes than anybody has: a bounded number is kept.
        for i in 0..BLOBS_MAX as u64 + 50 {
            let head = Head { v: 1, group: a.s.group().id, key, author: a.s.id(), slot: Short(random()), copy: 3_000 + i };
            let blob = encode(&Blob::seal(a.s.who(), &secret, head, &encode(&(DocId::new("themes", &format!("t{i}")), doc("name", Val::text("t"), NOW)))));
            b.s.take(&[blob], &["settings".to_string(), "themes".to_string()].into(), NOW).unwrap();
        }
        assert!(b.s.state.docs.len() <= BLOBS_MAX && b.s.state.seen.len() <= 2 * BLOBS_MAX);
    }

    #[test]
    fn keys_and_state_are_for_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let mut a = pc();
        let id = a.s.id();
        let dir = a.dir.path().join("sync");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&dir), mode(&dir.join("key")), mode(&dir.join("state"))), (0o700, 0o600, 0o600));
        a.open_again();
        assert_eq!(a.s.id(), id);
        // A broken state starts a new group; the old file stays beside.
        std::fs::write(dir.join("state"), b"\x01nonsense").unwrap();
        let g = a.s.group().id;
        a.open_again();
        assert!(a.s.id() == id && a.s.group().id != g && dir.join("state.old").exists());
    }

    #[test]
    fn a_computer_put_back_to_an_old_state_is_heard_again() {
        let (mut a, mut b) = (pc(), pc());
        pair(&mut a, &mut b);
        let old = std::fs::read(a.dir.path().join("sync/state")).unwrap();
        for i in 1..4 {
            a.put("settings.conf", &format!("gap={i}\n"));
            meet(&mut a, &mut b, NOW + i).unwrap();
        }
        std::fs::write(a.dir.path().join("sync/state"), old).unwrap();
        a.open_again();
        // The old state has other names for its documents only when it had none yet.
        a.put("settings.conf", "gap=7\n");
        meet(&mut a, &mut b, NOW + 10).unwrap();
        a.put("settings.conf", "gap=8\n");
        meet(&mut a, &mut b, NOW + 11).unwrap();
        assert!(b.text("settings.conf").contains("gap=8"));
    }
}
