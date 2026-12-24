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
//!
//! With a server ([`crate::shelf`]) it is the same in other words: [`Store::shelf_list`]
//! says what to fetch, [`Store::shelf_take`] merges it, and [`Store::shelf_put`] gives
//! what nobody has put there yet.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::browser;
use crate::clock::Clock;
use crate::crypto::{decode, encode, random, Blob, Head, Identity, Refused, BLOB_MAX};
use crate::doc::{Doc, DocId, Val};
use crate::group::{Envelope, Group, Op};
use crate::id::{Id, Short};
use crate::items::{self, Docs, Places, Touched, COMPUTERS, THERE};
use crate::pair::Card;
use crate::paper::Paper;
use crate::shelf::{Done, List, Put, Want, SLOTS_MAX};

/// The most bytes of each message, checked before they are read.
pub const HELLO_MAX: usize = 256 * 1024;
pub const OFFER_MAX: usize = 128 * 1024;
pub const SEALED_MAX: usize = BLOB_MAX + 1024;
/// The most documents one exchange carries, and the bytes of them all.
pub const BLOBS_MAX: usize = 256;
pub const TOTAL_MAX: usize = 8 * 1024 * 1024;
/// The most documents there are.
const DOCS_MAX: usize = 1024;
/// Replaced values kept.
const PAST_MAX: usize = 100;
/// Computers still to be told that they are out, or that this one left.
const UNTOLD_MAX: usize = 32;
/// Of the messages, and of the state's file.
const VERSION: u8 = 1;
const STATE: u8 = 2;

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

/// What is known of a document on a server without fetching it again.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Known {
    copy: u64,
    /// The group's key it is sealed with.
    key: Short,
    /// Which document, and its content; nothing when it could not be opened.
    what: Option<(DocId, Id)>,
    /// It was merged here (or comes from here).
    taken: bool,
}

/// A server, as this computer saw it last.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Shelf {
    known: BTreeMap<(Id, Short), Known>,
    used: u64,
    limit: u64,
    days: u32,
    full: bool,
}

/// What a server said of itself, for the settings page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Room {
    pub used: u64,
    pub limit: u64,
    pub days: u32,
    pub full: bool,
}

/// Documents with files of their own: they are large, and one bookmark more must not
/// write all the others again.
fn apart(id: &DocId) -> bool {
    browser::ITEMS.contains(&id.item.as_str())
}

#[derive(Clone)]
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
    shelves: BTreeMap<Id, Shelf>,
    /// Where the servers are that were removed and do not know it yet.
    goodbye: BTreeMap<Id, Vec<String>>,
    mark: browser::Mark,
}

/// The fields of version 1, in their order.
type First = (Group, Docs, Clock, u64, BTreeMap<DocId, Short>, BTreeMap<(Id, Short), u64>, Vec<Kept>, BTreeMap<Id, u64>, Vec<(Id, Vec<Op>)>);
type Second = (BTreeMap<Id, Shelf>, BTreeMap<Id, Vec<String>>, browser::Mark);

impl State {
    fn new(who: &Identity) -> State {
        State::of((Group::found(who), Docs::new(), Clock::default(), 0, BTreeMap::new(), BTreeMap::new(), Vec::new(), BTreeMap::new(), Vec::new()), Second::default())
    }

    fn of((group, docs, clock, copies, slots, seen, past, met, untold): First, (shelves, goodbye, mark): Second) -> State {
        State { group, docs, clock, copies, slots, seen, past, met, untold, shelves, goodbye, mark }
    }

    /// `b` begins with the version.
    fn read(b: &[u8]) -> Option<State> {
        match b.split_first()? {
            (1, b) => Some(State::of(decode(b).ok()?, Second::default())),
            (2, b) => decode::<(First, Second)>(b).ok().map(|(a, b)| State::of(a, b)),
            _ => None,
        }
    }

    fn bytes(&self) -> Zeroizing<Vec<u8>> {
        let docs: BTreeMap<&DocId, &Doc> = self.docs.iter().filter(|(id, _)| !apart(id)).collect();
        let first = (&self.group, docs, &self.clock, self.copies, &self.slots, &self.seen, &self.past, &self.met, &self.untold);
        let mut b = Zeroizing::new(vec![STATE]);
        b.extend_from_slice(&Zeroizing::new(encode(&(first, (&self.shelves, &self.goodbye, &self.mark)))));
        b
    }
}

pub struct Store {
    dir: PathBuf,
    places: Places,
    who: Identity,
    state: State,
    /// Documents to be written to their own files.
    dirty: BTreeSet<DocId>,
    /// The last exchange did not carry everything.
    more: bool,
    /// A recovery code that was typed here, until the browser's vault has the keys of
    /// the logins. Never written down.
    paper: Option<Identity>,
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

/// A document sealed for a server.
pub struct Sealed {
    pub head: Head,
    pub bytes: Vec<u8>,
    what: (DocId, Id),
}

type Plain = (DocId, Id, Zeroizing<Vec<u8>>);

fn plain((id, d): (&DocId, &Doc)) -> Plain {
    (id.clone(), d.digest(), Zeroizing::new(encode(&(id, d))))
}

/// What came of taking documents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Taken {
    /// Something is new here, and may be to the others.
    pub changed: bool,
    pub touched: Touched,
    /// There is more to fetch or to give than one exchange carries.
    pub more: bool,
}

/// What a computer says of itself to its group.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    pub name: String,
    pub items: Vec<String>,
    /// Where it was last: `ip:port`, and the relay it uses.
    pub addrs: Vec<String>,
    pub relay: String,
    /// Of a server: the addresses written in its settings.
    pub public: Vec<String>,
}

fn seed_of(path: &Path) -> Option<Zeroizing<[u8; 32]>> {
    let b = Zeroizing::new(std::fs::read(path).ok()?);
    Some(Zeroizing::new(b.as_slice().try_into().ok()?))
}

impl Store {
    /// Opens what is in `dir`, or starts anew: with a key of its own and a group of one.
    pub fn open(dir: &Path, config: &Path, browser: &Path) -> std::io::Result<Store> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        let places = Places { config: config.into(), deleted: dir.join("deleted-themes"), browser: browser.into() };
        let who = seed_of(&dir.join("key")).map(|s| Identity::from_seed(&s));
        let state = std::fs::read(dir.join("state")).ok().map(Zeroizing::new);
        let (who, known) = match who {
            Some(w) => (w, state.as_ref().and_then(|b| State::read(b))),
            None => (Identity::new(), None),
        };
        if known.is_none() && state.is_some() {
            // Not understood: kept beside, not thrown away.
            std::fs::rename(dir.join("state"), dir.join("state.old"))?;
        }
        let fresh = known.is_none();
        let state = known.unwrap_or_else(|| State::new(&who));
        let mut s = Store { dir: dir.into(), places, who, state, dirty: BTreeSet::new(), more: false, paper: None };
        if fresh {
            let _ = std::fs::remove_dir_all(s.dir.join("docs"));
            items::write(&s.dir.join("key"), &*s.who.seed(), 0o600)?;
            s.save()?;
        }
        s.load_docs();
        Ok(s)
    }

    fn load_docs(&mut self) {
        for f in std::fs::read_dir(self.dir.join("docs")).into_iter().flatten().flatten() {
            let Some((id, d)) = std::fs::read(f.path()).ok().and_then(|b| decode::<(DocId, Doc)>(&b).ok()) else {
                // Cut short: the browser's database and the others still have it.
                let _ = std::fs::remove_file(f.path());
                continue;
            };
            if apart(&id) && items::is_doc(&id) {
                // The document may be newer than the state beside it.
                d.records.values().for_each(|r| self.state.clock.saw(&r.stamp));
                self.state.docs.insert(id, d);
            }
        }
    }

    fn doc_file(&self, id: &DocId) -> PathBuf {
        let h = Id(crate::crypto::hash("file of a document", &[id.item.as_bytes(), id.name.as_bytes()])).to_string();
        self.dir.join("docs").join(&h[..32])
    }

    fn save(&mut self) -> std::io::Result<()> {
        while let Some(id) = self.dirty.first().cloned() {
            let path = self.doc_file(&id);
            match self.state.docs.get(&id) {
                Some(d) => items::write(&path, &Zeroizing::new(encode(&(&id, d))), 0o600)?,
                None => match std::fs::remove_file(&path) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                },
            }
            self.dirty.remove(&id);
        }
        items::write(&self.dir.join("state"), &self.state.bytes(), 0o600)
    }

    fn mark_dirty(&mut self, ids: impl IntoIterator<Item = DocId>) {
        self.dirty.extend(ids.into_iter().filter(apart));
    }

    /// Saves, or says so: what is in memory stays good, and the next save has it too.
    fn keep(&mut self) {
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
        self.state.group.roster().is_out(id)
    }

    /// The other computers of the group.
    pub fn others(&self) -> Vec<Id> {
        self.state.group.roster().members.into_keys().filter(|i| *i != self.id() && !self.is_paper(i)).collect()
    }

    /// The servers that keep the group's documents.
    pub fn servers(&self) -> Vec<Id> {
        self.state.group.roster().servers.into_iter().collect()
    }

    fn said(&self, id: &Id, what: &str) -> &str {
        self.state.docs.get(&DocId::new(COMPUTERS, "")).and_then(|d| d.get(&format!("{id}.{what}"))).and_then(Val::as_text).unwrap_or_default()
    }

    fn is_paper(&self, id: &Id) -> bool {
        self.said(id, "kind") == "paper"
    }

    /// The recovery codes that are good, and when each was made (ms).
    pub fn papers(&self) -> Vec<(Id, u64)> {
        let when = |i: &Id| self.state.docs.get(&DocId::new(COMPUTERS, "")).and_then(|d| d.records.get(&format!("{i}.kind"))).map_or(0, |r| r.stamp.at);
        self.state.group.roster().members.into_keys().filter(|i| self.is_paper(i)).map(|i| (i, when(&i))).collect()
    }

    pub fn room(&self, server: &Id) -> Room {
        self.state.shelves.get(server).map(|s| Room { used: s.used, limit: s.limit, days: s.days, full: s.full }).unwrap_or_default()
    }

    // ---------- membership ----------

    pub fn card(&self, name: &str) -> Card {
        Card { id: self.id(), box_id: self.who.box_id(), name: name.into(), group: self.state.group.id, others: self.has_company() }
    }

    /// Is there anything in the group that would be left behind?
    fn has_company(&self) -> bool {
        let r = self.state.group.roster();
        r.members.len() > 1 || !r.servers.is_empty()
    }

    /// Takes the server of `card` on. Returns what it needs to know, which is no key.
    pub fn admit_server(&mut self, card: &Card, consent: Vec<u8>, now: u64) -> Result<Vec<u8>, Refused> {
        if !self.state.group.is_server(&card.id) {
            self.state.group.serve(&self.who, card.id, card.box_id, consent)?;
        }
        self.say(card.id, &[("kind", "server"), ("name", &card.name)], now);
        self.keep();
        Ok(encode(&(self.state.group.id, self.state.group.ops())))
    }

    /// Where a server was found, until it says so itself: without a word of it nobody would
    /// find it where calls do not get through, over a VPN or the internet.
    pub fn place(&mut self, server: Id, addrs: &[String], public: &[String], now: u64) {
        if self.state.group.is_server(&server) && self.about(&server).addrs.is_empty() {
            self.say(server, &[("addrs", &addrs.join(",")), ("public", &public.join(","))], now);
            self.keep();
        }
    }

    /// Puts down what the group is to know of a member that does not speak for itself.
    fn say(&mut self, id: Id, what: &[(&str, &str)], now: u64) -> bool {
        let me = self.id();
        let State { docs, clock, .. } = &mut self.state;
        let d = docs.entry(DocId::new(COMPUTERS, "")).or_default();
        let mut changed = false;
        for (k, v) in what {
            let k = format!("{id}.{k}");
            if d.get(&k).and_then(Val::as_text).unwrap_or_default() != *v {
                d.set(&k, Some(Val::text(v)), clock.tick(now, me));
                changed = true;
            }
        }
        changed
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
        let r = self.state.group.roster();
        let members = r.members;
        self.state.met.retain(|id, _| members.contains_key(id) || r.servers.contains(id));
        self.state.shelves.clear();
        self.state.seen.retain(|(id, _), _| members.contains_key(id));
        // Another group is another place: old names for the documents would link the two.
        self.state.slots.clear();
    }

    pub fn remove(&mut self, id: Id, now: u64) {
        if self.state.group.is_server(&id) {
            let about = self.about(&id);
            self.state.goodbye.insert(id, about.addrs.into_iter().chain(about.public).collect());
            self.state.shelves.remove(&id);
        }
        self.state.group.remove(&self.who, id);
        self.owe(id);
        self.state.met.remove(&id);
        self.state.seen.retain(|(i, _), _| *i != id);
        self.drop_records(now);
        self.keep();
    }

    /// The names and addresses of computers that are out go too.
    fn drop_records(&mut self, now: u64) {
        let (r, me) = (self.state.group.roster(), self.id());
        self.state.shelves.retain(|id, _| r.servers.contains(id));
        let State { docs, clock, .. } = &mut self.state;
        let out = |id: Option<&str>| id.and_then(|id| id.parse().ok()).is_none_or(|id: Id| !r.members.contains_key(&id) && !r.servers.contains(&id));
        if let Some(d) = docs.get_mut(&DocId::new(COMPUTERS, "")) {
            let gone: Vec<String> = d.records.iter().filter(|(k, r)| r.val.is_some() && out(k.split('.').next())).map(|(k, _)| k.clone()).collect();
            for k in gone {
                d.set(&k, None, clock.tick(now, me));
            }
        }
        // Nobody seals the logins' key for their vaults any more.
        let keys = DocId::new(browser::PASSWORDS, "keys");
        if let Some(d) = docs.get_mut(&keys) {
            let gone: Vec<String> = d.records.iter().filter(|(k, r)| r.val.is_some() && out(k.rsplit('.').next())).map(|(k, _)| k.clone()).collect();
            if !gone.is_empty() {
                gone.iter().for_each(|k| d.set(k, None, clock.tick(now, me)));
                self.dirty.insert(keys);
            }
        }
    }

    // ---------- the recovery code ----------

    /// Makes a recovery code, in the place of the one there was. It is told once.
    pub fn new_paper(&mut self, now: u64) -> Result<Paper, Refused> {
        self.drop_papers(now);
        let paper = Paper::new();
        let who = paper.identity();
        let consent = crate::group::consent(&who, &self.state.group.id);
        self.state.group.add(&self.who, who.id(), who.box_id(), consent)?;
        self.say(who.id(), &[("kind", "paper")], now);
        self.keep();
        Ok(paper)
    }

    pub fn drop_papers(&mut self, now: u64) {
        for (id, _) in self.papers() {
            self.state.group.remove(&self.who, id);
        }
        self.drop_records(now);
        self.keep();
    }

    /// A recovery code was typed here. In the group already: it only has to open the
    /// logins again ([`Store::scan`] sees to that). True when that is all.
    pub fn use_paper(&mut self, paper: &Paper) -> bool {
        let who = paper.identity();
        let member = self.is_member(&who.id());
        self.paper = Some(who);
        member
    }

    /// What a server told who holds a recovery code: the group, with this computer let in
    /// by it. Nothing is changed here before [`Store::adopt`].
    pub fn recovered(&self, paper: &Identity, ops: &[Op], envelopes: &[Envelope]) -> Result<Group, Refused> {
        let mut g = Group::of(ops)?;
        // The code's own signature is in the statement that let it in: nobody can make up
        // a group that has it.
        if !g.has(&paper.id()) {
            return Err(Refused::Stranger);
        }
        if self.has_company() && g.id != self.state.group.id {
            return Err(Refused::Group);
        }
        for e in envelopes {
            let _ = g.take(paper, e);
        }
        if g.keys().next().is_none() {
            return Err(Refused::NoKey);
        }
        if !g.has(&self.id()) {
            g.add(paper, self.id(), self.who.box_id(), self.consent(&g.id))?;
        }
        Ok(g)
    }

    pub fn adopt(&mut self, g: Group) {
        self.state.group = g;
        self.state.group.renew();
        self.forget_others();
        self.keep();
    }

    /// Says to the others that it goes ([`Store::hello`] carries it), before
    /// [`Store::reset`].
    pub fn leave(&mut self) {
        let me = self.id();
        let servers = self.servers();
        self.state.group.remove(&self.who, me);
        for id in self.others().into_iter().chain(servers) {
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
        self.state.goodbye.remove(id);
        if self.state.untold.len() != had {
            self.keep();
        }
    }

    /// Servers that were removed while they were off, and where they were.
    pub fn goodbyes(&self) -> Vec<(Id, Vec<String>)> {
        self.state.goodbye.iter().map(|(id, a)| (*id, a.clone())).collect()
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
        self.paper = None;
        // The vault keeps its keys of the logins; the vaults of the others are others'.
        let keys = DocId::new(browser::PASSWORDS, "keys");
        if self.state.docs.remove(&keys).is_some() {
            self.dirty.insert(keys);
        }
        self.forget_others();
        items::write(&self.dir.join("key"), &*self.who.seed(), 0o600)?;
        self.save()
    }

    // ---------- what is here ----------

    /// Looks for changes made on this computer. True when there are some.
    pub fn scan(&mut self, shared: &BTreeSet<String>, now: u64) -> bool {
        let me = self.id();
        self.mend(now);
        let before = self.state.mark.clone();
        let mut changed = Vec::new();
        for item in items::ITEMS.iter().filter(|i| shared.contains(**i)) {
            if browser::ITEMS.contains(item) {
                changed.extend(self.scan_browser(item, now));
            } else {
                let State { docs, clock, .. } = &mut self.state;
                changed.extend(self.places.scan(item, docs, clock, now, me));
            }
        }
        let new = !changed.is_empty();
        self.mark_dirty(changed);
        if new || self.state.mark != before {
            self.keep();
        }
        new
    }

    fn scan_browser(&mut self, item: &str, now: u64) -> Vec<DocId> {
        let Some(db) = browser::open(&self.places.browser) else { return Vec::new() };
        let me = self.id();
        let done = (|| {
            let mut out = Vec::new();
            if item == browser::PASSWORDS {
                browser::share_logins(&db, Some(&me))?;
                self.see_to_the_vault(&db)?;
                let lost = browser::take_lost(&db)?;
                for (name, group) in lost.into_iter().fold(BTreeMap::<String, Vec<(String, Val)>>::new(), |mut m, (k, v)| {
                    m.entry(k.get(..1).unwrap_or("").to_string()).or_default().push((k, Val::Text(v)));
                    m
                }) {
                    let doc = DocId::new(item, &name);
                    let values: Vec<(String, Val)> = group.into_iter().filter(|(k, v)| items::wanted(&doc, k, Some(v))).collect();
                    let from = values.first().and_then(|(k, _)| self.state.docs.get(&doc)?.records.get(k)).map_or(me, |r| r.stamp.by);
                    if !values.is_empty() {
                        self.keep_past(Kept { n: 0, at: now, from, doc, values, gone: false });
                    }
                }
            }
            let State { docs, clock, mark, .. } = &mut self.state;
            out.extend(browser::scan(&db, item, docs, clock, now, me, mark)?);
            // A database not seen before gets what the documents have.
            if mark.db.get(item) != browser::get(&db, browser::META, "db")?.as_ref() {
                browser::apply(&db, item, docs, &BTreeSet::new(), mark)?;
            }
            Ok::<_, lite_compat::errors::AppError>(out)
        })();
        done.unwrap_or_else(|e| {
            // Busy, or broken: another time.
            eprintln!("lite-sync: the browser's {item}: {e}");
            Vec::new()
        })
    }

    /// The vaults' public keys in the browser's table are those of the group's members,
    /// the recovery code's among them; and a code typed here opens the logins for this
    /// computer's vault as soon as there is one.
    fn see_to_the_vault(&mut self, db: &lite_compat::db::Db) -> Result<(), lite_compat::errors::AppError> {
        use browser::{all, put, PUB, WRAP};
        let (members, me) = (self.state.group.roster().members, self.id());
        let pubs = all(db, PUB)?;
        let here = |id: &str| id.parse::<Id>().is_ok_and(|i| members.contains_key(&i));
        for k in pubs.keys().filter(|k| !here(k)) {
            put(db, PUB, k, None)?;
        }
        let wraps = all(db, WRAP)?;
        for k in wraps.keys().filter(|k| !here(k.rsplit('.').next().unwrap_or(""))) {
            put(db, WRAP, k, None)?;
        }
        for (id, _) in self.papers() {
            let v = format!("paper:{}", members[&id]);
            if pubs.get(&id.to_string()) != Some(&v) {
                put(db, PUB, &id.to_string(), Some(&v))?;
            }
        }
        let Some(paper) = &self.paper else { return Ok(()) };
        let Some(mine) = pubs.get(&me.to_string()).and_then(|p| p.parse::<Id>().ok()) else { return Ok(()) };
        let of = |k: &str| k.split_once('.').filter(|(_, id)| *id == paper.id().to_string()).map(|(vk, _)| vk.to_string());
        let mut done = false;
        let known = self.state.docs.get(&DocId::new(browser::PASSWORDS, "keys"));
        for (k, r) in known.into_iter().flat_map(|d| &d.records) {
            let Some(vk) = k.strip_prefix("wrap.").and_then(of) else { continue };
            let Some(secret) = r.val.as_ref().and_then(Val::as_text).and_then(crate::crypto::unhex).and_then(|b| paper.unseal(&b).ok()) else { continue };
            put(db, WRAP, &format!("{vk}.{me}"), Some(&crate::crypto::hex(&crate::crypto::seal_to(&mine, &secret))))?;
            done = true;
        }
        if done {
            self.paper = None;
        }
        Ok(())
    }

    /// Tells the browser what is shared, when that changed.
    pub fn share(&self, shared: &BTreeSet<String>) {
        if let Some(db) = browser::open(&self.places.browser) {
            let me = self.id();
            let _ = browser::share_logins(&db, shared.contains(browser::PASSWORDS).then_some(&me));
        }
    }

    /// The clock was years ahead, and is right again: what was stamped then is stamped
    /// anew.
    fn mend(&mut self, now: u64) {
        let me = self.id();
        let State { docs, clock, .. } = &mut self.state;
        if clock.mend(now) {
            for (id, d) in docs.iter_mut() {
                for r in d.records.values_mut().filter(|r| Clock::allows(now, &r.stamp).is_err()) {
                    r.stamp = clock.tick(now, me);
                    if apart(id) {
                        self.dirty.insert(id.clone());
                    }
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
        let get = |k: &str| self.said(id, k).to_string();
        let list = |k: &str| get(k).split(',').filter(|s| !s.is_empty()).take(16).map(String::from).collect();
        About { name: crate::config::clean_name(&get("name")), items: list("items"), addrs: list("addrs"), relay: get("relay"), public: list("public") }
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

    /// Is there more to give than the last [`Store::blobs`] or [`Store::shelf_put`] did?
    pub fn more(&self) -> bool {
        self.more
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
        let send: Vec<Plain> = self.shared(&both).filter(|(id, d)| theirs.get(id) != Some(&&d.digest())).map(plain).collect();
        self.seal_all(send).into_iter().map(|s| s.bytes).collect()
    }

    /// Seals as many documents as one exchange carries.
    fn seal_all(&mut self, send: Vec<Plain>) -> Vec<Sealed> {
        self.more = false;
        let Some((key, secret)) = self.state.group.key().map(|k| (k.id, Zeroizing::new(*k.secret()))) else { return Vec::new() };
        let (group, author) = (self.state.group.id, self.id());
        let mut out: Vec<Sealed> = Vec::new();
        let mut total = 0;
        for (id, digest, data) in send {
            if data.len() + 2048 > BLOB_MAX {
                eprintln!("lite-sync: a document of {} is too large to send", id.item);
                continue;
            }
            if out.len() == BLOBS_MAX || total + data.len() + 4096 > TOTAL_MAX {
                self.more = true;
                break;
            }
            self.state.copies += 1;
            let slot = *self.state.slots.entry(id.clone()).or_insert_with(|| Short(random()));
            let head = Head { v: 1, group, key, author, slot, copy: self.state.copies };
            let bytes = encode(&Blob::seal(&self.who, &secret, head.clone(), &data));
            total += bytes.len();
            out.push(Sealed { head, bytes, what: (id, digest) });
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

    // ---------- with a server ----------

    /// Takes the statements a server carries. What they say counts, not that it says so:
    /// they are signed by the group's computers. An error: this computer is out
    /// ([`Refused::Group`]), or the server is.
    pub fn take_greeting(&mut self, server: &Id, b: &[u8], now: u64) -> Result<(), Refused> {
        if !self.state.group.is_server(server) {
            return Err(Refused::Stranger);
        }
        let g: crate::shelf::Greeting = decode(b)?;
        if g.v != crate::shelf::V {
            return Err(Refused::Malformed);
        }
        if self.state.group.learn(&g.ops)? {
            self.drop_records(now);
            self.keep();
        }
        if !self.is_member(&self.id()) {
            return Err(Refused::Group);
        }
        if !self.state.group.is_server(server) {
            return Err(Refused::Stranger);
        }
        Ok(())
    }

    /// What to fetch of a server's list. Its keys for this computer are taken in.
    pub fn shelf_list(&mut self, server: &Id, list: &List, shared: &BTreeSet<String>, now: u64) -> Want {
        for e in &list.envelopes {
            // Signed by a member, or passed over.
            let _ = self.state.group.take(&self.who, e);
        }
        let name = crate::config::clean_name(&list.name);
        let join = |v: &[String]| v.iter().filter(|a| a.len() <= 260 && !a.contains(|c: char| c == ',' || c.is_control())).take(8).cloned().collect::<Vec<_>>().join(",");
        let relay = crate::config::clean_relay(&list.relay).unwrap_or_default();
        self.say(*server, &[("kind", "server"), ("name", &name), ("addrs", &join(&list.addrs)), ("public", &join(&list.public)), ("relay", &relay)], now);
        let me = self.id();
        let State { group, shelves, seen, copies, .. } = &mut self.state;
        let s = shelves.entry(*server).or_default();
        (s.used, s.limit, s.days) = (list.used, list.limit, list.days);
        let there: BTreeMap<(Id, Short), u64> = list.items.iter().map(|i| ((i.author, i.slot), i.copy)).collect();
        s.known.retain(|k, v| there.get(k) == Some(&v.copy));
        let r = group.roster();
        let (mut want, mut total) = (Want::default(), 0);
        self.more = false;
        for i in &list.items {
            if i.author == me {
                // This computer was put back to an old state: go on from there.
                *copies = (*copies).max(i.copy.min(u64::MAX / 2));
                continue;
            }
            let known = match s.known.get(&(i.author, i.slot)) {
                Some(Known { what: Some((doc, _)), taken, .. }) => *taken || !(doc.item == COMPUTERS || shared.contains(&doc.item)),
                Some(Known { what: None, key, .. }) => group.key_named(key).is_none(),
                None => false,
            };
            // Older than what its author gave this computer directly.
            let old = seen.get(&(i.author, i.slot)).is_some_and(|c| i.copy < *c);
            if known || old || !r.members.contains_key(&i.author) || i.size as usize > SEALED_MAX {
                continue;
            }
            if want.items.len() == BLOBS_MAX || total + i.size as usize > TOTAL_MAX {
                self.more = true;
                break;
            }
            total += i.size as usize;
            want.items.push((i.author, i.slot, i.copy));
        }
        want
    }

    /// Takes what a server sent for `want`. One that was altered refuses it all; one this
    /// computer cannot open, or knows a later copy of, is passed over.
    pub fn shelf_take(&mut self, server: &Id, want: &Want, blobs: &[Vec<u8>], shared: &BTreeSet<String>, now: u64) -> Result<Taken, Refused> {
        let more = self.more;
        let asked: BTreeSet<(Id, Short, u64)> = want.items.iter().copied().collect();
        let (mut news, mut known) = (Vec::new(), Vec::new());
        for b in blobs {
            let blob: Blob = decode(b)?;
            let (at, key) = ((blob.head.author, blob.head.slot, blob.head.copy), blob.head.key);
            if !asked.contains(&at) {
                return Err(Refused::Malformed);
            }
            let mut k = Known { copy: at.2, key, what: None, taken: false };
            match self.open_blob(b, false) {
                Ok((h, id, d)) => {
                    if d.check(now).is_err() {
                        // The clock of one computer is wrong: that must not keep all the
                        // others' documents from this one. It is asked for again.
                        continue;
                    }
                    k.what = Some((id.clone(), d.digest()));
                    if self.state.seen.get(&(at.0, at.1)).is_none_or(|c| at.2 >= *c) {
                        k.taken = id.item == COMPUTERS || shared.contains(&id.item);
                        news.push((h, id, d));
                    }
                }
                // No key yet, somebody who is out, or an item of a newer version.
                Err(Refused::NoKey | Refused::Stranger | Refused::Malformed) if blob.check().is_ok() => {}
                Err(e) => return Err(e),
            }
            known.push(((at.0, at.1), k));
        }
        let mut out = self.merge_all(news, shared, now)?;
        self.state.shelves.entry(*server).or_default().known.extend(known);
        self.keep();
        out.more = more && !blobs.is_empty();
        Ok(out)
    }

    /// What the server lacks: the documents nobody has put there as they are here, sealed
    /// with the key in use, and that key for who has not got it from there yet.
    pub fn shelf_put(&mut self, server: &Id, list: &List, shared: &BTreeSet<String>) -> (Put, Vec<Sealed>) {
        self.state.group.renew();
        let me = self.id();
        let r = self.state.group.roster();
        let Some(key) = self.state.group.key().map(|k| k.id) else { return Default::default() };
        let missing = r.members.keys().filter(|m| **m != me && !list.has.contains(&(**m, key)));
        let envelopes = missing.filter_map(|m| self.state.group.envelope(&self.who, m)).collect();
        let empty = Shelf::default();
        let shelf = self.state.shelves.get(server).unwrap_or(&empty);
        let have: BTreeSet<(&DocId, &Id)> = shelf.known.values().filter(|k| k.key == key).filter_map(|k| k.what.as_ref()).map(|(id, d)| (id, d)).collect();
        let send = self.shared(shared).filter(|(id, d)| !have.contains(&(*id, &d.digest()))).map(plain).collect();
        let used: BTreeSet<Short> = self.shared(shared).filter_map(|(id, _)| self.state.slots.get(id)).copied().collect();
        let drop = list.items.iter().filter(|i| i.author == me && !used.contains(&i.slot)).map(|i| i.slot).take(SLOTS_MAX).collect();
        let blobs = self.seal_all(send);
        (Put { ops: Vec::new(), envelopes, drop }, blobs)
    }

    /// The server kept the first of `blobs`.
    pub fn shelf_done(&mut self, server: &Id, blobs: &[Sealed], done: Done) {
        let s = self.state.shelves.entry(*server).or_default();
        s.full = done.full;
        for b in blobs.iter().take(done.stored as usize) {
            let h = &b.head;
            s.known.insert((h.author, h.slot), Known { copy: h.copy, key: h.key, what: Some(b.what.clone()), taken: true });
        }
        self.keep();
    }

    /// Brings back what `item` had at another time, out of a server's old copies: each
    /// value that is another now is changed back, here and now. What was added since
    /// stays.
    pub fn restore(&mut self, item: &str, blobs: &[Vec<u8>], now: u64) -> Result<Option<Touched>, Refused> {
        let mut then: BTreeMap<DocId, Doc> = BTreeMap::new();
        for b in blobs {
            if let Ok((_, id, d)) = self.open_blob(b, true) {
                if id.item == item {
                    then.entry(id.clone()).or_default().merge(&d, &mut Clock::default(), |k, v| items::wanted(&id, k, v));
                }
            }
        }
        if then.is_empty() {
            return Ok(None);
        }
        self.scan(&[item.to_string()].into(), now);
        let me = self.id();
        let State { docs, clock, .. } = &mut self.state;
        let mut touched = BTreeSet::new();
        for (id, old) in then {
            let d = docs.entry(id.clone()).or_default();
            for (k, r) in old.records.into_iter().filter(|(_, r)| r.val.is_some()) {
                if d.get(&k) != r.val.as_ref() {
                    d.set(&k, r.val, clock.tick(now, me));
                    touched.insert(id.clone());
                }
            }
        }
        self.mark_dirty(touched.iter().cloned());
        let t = self.apply(item, &touched).map_err(|_| Refused::Malformed)?;
        self.keep();
        Ok(Some(t))
    }

    /// Opens a document of the group that is news.
    fn unseal(&self, b: &[u8]) -> Result<(Head, DocId, Doc), Refused> {
        if b.len() > SEALED_MAX {
            return Err(Refused::Malformed);
        }
        let blob: Blob = decode(b)?;
        if blob.head.group == self.state.group.id && self.state.seen.get(&(blob.head.author, blob.head.slot)).is_some_and(|c| blob.head.copy <= *c) {
            return Err(Refused::Replayed);
        }
        self.open_blob(b, false)
    }

    /// Opens a document of the group, whoever brought it and however old it is; `own`: one
    /// of this computer's too.
    fn open_blob(&self, b: &[u8], own: bool) -> Result<(Head, DocId, Doc), Refused> {
        if b.len() > SEALED_MAX {
            return Err(Refused::Malformed);
        }
        let blob: Blob = decode(b)?;
        if blob.head.group != self.state.group.id {
            return Err(Refused::Group);
        }
        if (blob.head.author == self.id() && !own) || !self.is_member(&blob.head.author) {
            return Err(Refused::Stranger);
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
        self.merge_all(news, shared, now)
    }

    fn merge_all(&mut self, news: Vec<(Head, DocId, Doc)>, shared: &BTreeSet<String>, now: u64) -> Result<Taken, Refused> {
        if news.is_empty() {
            return Ok(Taken::default());
        }
        // From here to the files nothing waits: a change made here a moment ago is seen
        // first, and what is written is what the documents say.
        self.scan(shared, now);
        let touched: BTreeSet<DocId> = news.iter().map(|(_, id, _)| id.clone()).collect();
        let before: Vec<(DocId, Option<Doc>)> = touched.iter().map(|id| (id.clone(), self.state.docs.get(id).cloned())).collect();
        let (clock, seen, past) = (self.state.clock, self.state.seen.clone(), self.state.past.clone());
        let mut out = Taken::default();
        for (h, id, d) in news {
            let slots = self.state.seen.keys().filter(|(a, _)| *a == h.author).count();
            if slots >= 2 * DOCS_MAX {
                self.state.seen.retain(|(a, _), _| *a != h.author);
            }
            self.state.seen.insert((h.author, h.slot), h.copy);
            if id.item == COMPUTERS || shared.contains(&id.item) {
                out.changed |= self.merge(&id, &d, now);
            }
        }
        for item in items::ITEMS.iter().filter(|i| shared.contains(**i) && touched.iter().any(|id| id.item == **i)) {
            match self.apply(item, &touched) {
                Ok(t) => out.touched = out.touched.and(t),
                Err(e) => {
                    // Not written: not taken either, or the old files would look like a
                    // change made here.
                    eprintln!("lite-sync: {item}: {e}");
                    for (id, d) in before {
                        match d {
                            Some(d) => self.state.docs.insert(id, d),
                            None => self.state.docs.remove(&id),
                        };
                    }
                    (self.state.clock, self.state.seen, self.state.past) = (clock, seen, past);
                    return Err(Refused::Malformed);
                }
            }
        }
        self.mark_dirty(touched);
        self.drop_records(now);
        self.keep();
        Ok(out)
    }

    /// Brings the files, or the browser's database, to what the documents say.
    fn apply(&mut self, item: &str, touched: &BTreeSet<DocId>) -> std::io::Result<Touched> {
        if !browser::ITEMS.contains(&item) {
            return self.places.apply(item, &self.state.docs);
        }
        // Until the browser has a database the documents keep it ([`Store::scan`]).
        let Some(db) = browser::open(&self.places.browser) else { return Ok(Touched::default()) };
        let State { docs, mark, .. } = &mut self.state;
        let browser = browser::apply(&db, item, docs, touched, mark).map_err(|e| std::io::Error::other(e.to_string()))?;
        Ok(Touched { browser, ..Touched::default() })
    }

    fn merge(&mut self, id: &DocId, d: &Doc, now: u64) -> bool {
        let State { docs, clock, .. } = &mut self.state;
        if (!docs.contains_key(id) && docs.len() >= DOCS_MAX) || browser::is_past(id, now) {
            return false;
        }
        let mine = docs.entry(id.clone()).or_default();
        let was = mine.records.contains_key(THERE) && items::there(mine);
        let changes = mine.merge(d, clock, |k, v| items::wanted(id, k, v));
        let gone = was && !items::there(mine);
        if id.item == browser::HISTORY {
            // What was cleared or is too old does not come back with it.
            let tidied = browser::tidy(docs, now);
            self.mark_dirty(tidied);
        } else if id.item != COMPUTERS && id.name != "keys" {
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
        let touched: BTreeSet<DocId> = [k.doc.clone()].into();
        self.mark_dirty(touched.iter().cloned());
        let t = self.apply(&k.doc.item, &touched).ok()?;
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

    fn open(dir: &Path) -> Store {
        Store::open(&dir.join("sync"), &dir.join("lite"), &dir.join("browser.db")).unwrap()
    }

    fn pc() -> Pc {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("lite/themes")).unwrap();
        let s = open(dir.path());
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
            self.s = open(self.dir.path());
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
        for (item, name) in [("themes", "../../../.bashrc"), ("themes", "/etc/x"), ("settings", "ai.json"), ("mcp", ""), ("cookies", "")] {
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
        for i in 0..DOCS_MAX as u64 + 50 {
            let head = Head { v: 1, group: a.s.group().id, key, author: a.s.id(), slot: Short(random()), copy: 3_000 + i };
            let blob = encode(&Blob::seal(a.s.who(), &secret, head, &encode(&(DocId::new("themes", &format!("t{i}")), doc("name", Val::text("t"), NOW)))));
            b.s.take(&[blob], &["settings".to_string(), "themes".to_string()].into(), NOW).unwrap();
        }
        assert!(b.s.state.docs.len() <= DOCS_MAX && b.s.state.seen.len() <= 2 * DOCS_MAX);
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
