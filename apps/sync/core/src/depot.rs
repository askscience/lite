//! A server's side, without the network, as [`crate::store`] is a computer's: what
//! lite-sync-server keeps for a group, and what it lets whom do.
//!
//! It holds the group's statements, the keys in their envelopes and the sealed documents,
//! and can open none of them. It takes documents only from the computers of the group,
//! and from each only its own; what a computer that is out had left goes with it.
//!
//! On disk: `key` (this server's own identity), `state` (statements and envelopes) and a
//! file for each copy of a document, `objects/<author>/<slot>/<copy>-<time>`. The names
//! are the index: it is read once at the start, and no other file has to be right about
//! what is there. Larger things will come as more such files.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::crypto::{decode, encode, Blob, Identity, Refused};
use crate::group::{Envelope, Group, Op};
use crate::id::{Id, Short};
use crate::items::write;
use crate::pair::Card;
use crate::shelf::{Greeting, Item, List, Put, ITEMS_MAX, SLOTS_MAX, V};
use crate::store::SEALED_MAX;

const VERSION: u8 = 1;
const DAY: u64 = 86_400_000;
/// Keys kept for each computer: it may have been away through a few removals.
const KEYS: usize = 4;
/// Computers that are out and may still come to hear it.
const OUT_MAX: usize = 64;
/// How long a server that left waits for a computer to tell it.
const GOODBYE: u64 = 30 * DAY;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub bytes: u64,
    /// How long a replaced copy stays.
    pub days: u32,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    group: Option<Group>,
    envelopes: BTreeMap<(Id, Short), Envelope>,
    /// Who is out, with the statements up to that and no later ones.
    out: Vec<(Id, Vec<Op>)>,
    /// This server is out of a group. When it left by itself: since when, and what to
    /// tell the first computer that comes; the others hear it from that one.
    gone: Option<(u64, Vec<Op>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Copy {
    copy: u64,
    at: u64,
    size: u32,
}

pub struct Depot {
    dir: PathBuf,
    who: Identity,
    state: State,
    limits: Limits,
    /// The copies of each document, the one in use last.
    objects: BTreeMap<(Id, Short), Vec<Copy>>,
    used: u64,
}

/// What a server says of itself in its [`List`].
#[derive(Clone, Debug, Default)]
pub struct About {
    pub name: String,
    pub addrs: Vec<String>,
    pub public: Vec<String>,
    pub relay: String,
}

impl Depot {
    pub fn open(dir: &Path, limits: Limits) -> std::io::Result<Depot> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        let seed: Option<Zeroizing<[u8; 32]>> = std::fs::read(dir.join("key")).ok().map(Zeroizing::new).and_then(|b| b.as_slice().try_into().ok()).map(Zeroizing::new);
        let bytes = std::fs::read(dir.join("state")).ok();
        let state = bytes.as_deref().and_then(|b| b.split_first()).filter(|(v, _)| **v == VERSION).and_then(|(_, b)| decode::<State>(b).ok());
        if state.is_none() && bytes.is_some() {
            // Not understood: kept beside, not thrown away.
            std::fs::rename(dir.join("state"), dir.join("state.old"))?;
        }
        let known = seed.is_some();
        let who = seed.map_or_else(Identity::new, |s| Identity::from_seed(&s));
        let mut d = Depot { dir: dir.into(), who, state: state.filter(|_| known).unwrap_or_default(), limits, objects: BTreeMap::new(), used: 0 };
        if !known {
            write(&d.dir.join("key"), &*d.who.seed(), 0o600)?;
        }
        d.read_index();
        Ok(d)
    }

    fn read_index(&mut self) {
        let list = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().filter_map(|e| Some((e.file_name().into_string().ok()?, e))).collect::<Vec<_>>();
        for (author, a) in list(&self.dir.join("objects")) {
            let Ok(author) = author.parse::<Id>() else { continue };
            for (slot, s) in list(&a.path()) {
                let Ok(slot) = slot.parse::<Short>() else { continue };
                let mut copies = Vec::new();
                for (name, f) in list(&s.path()) {
                    let named = name.split_once('-').and_then(|(c, t)| Some((c.parse().ok()?, t.parse().ok()?)));
                    match (named, f.metadata()) {
                        (Some((copy, at)), Ok(m)) => copies.push(Copy { copy, at, size: m.len().min(u64::from(u32::MAX)) as u32 }),
                        // Half written when the power went.
                        _ => drop(std::fs::remove_file(f.path())),
                    }
                }
                copies.sort_by_key(|c| c.copy);
                self.used += copies.iter().map(|c| u64::from(c.size)).sum::<u64>();
                if !copies.is_empty() {
                    self.objects.insert((author, slot), copies);
                }
            }
        }
    }

    fn save(&self) -> std::io::Result<()> {
        let mut b = vec![VERSION];
        b.extend_from_slice(&encode(&self.state));
        write(&self.dir.join("state"), &b, 0o600)
    }

    fn keep(&self) {
        if let Err(e) = self.save() {
            eprintln!("lite-sync-server: {}: {e}", self.dir.display());
        }
    }

    pub fn who(&self) -> &Identity {
        &self.who
    }

    pub fn id(&self) -> Id {
        self.who.id()
    }

    pub fn used(&self) -> u64 {
        self.used
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// How many documents, and how many copies of them.
    pub fn count(&self) -> (usize, usize) {
        (self.objects.len(), self.objects.values().map(Vec::len).sum())
    }

    // ---------- the group ----------

    pub fn group(&self) -> Option<&Group> {
        self.state.group.as_ref()
    }

    /// The computers it lets in, and those that may come to hear that they are out, or
    /// that this server is.
    pub fn callers(&self) -> (BTreeSet<Id>, BTreeSet<Id>) {
        let members = self.group().map(|g| g.roster().members.into_keys().collect()).unwrap_or_default();
        let mut out: BTreeSet<Id> = self.state.out.iter().map(|(id, _)| *id).collect();
        if let Some(g) = self.state.gone.as_ref().and_then(|(_, ops)| Group::of(ops).ok()) {
            out.extend(g.roster().members.into_keys());
        }
        (members, out)
    }

    pub fn card(&self, name: &str) -> Card {
        let group = self.group().map_or(Short([0; 16]), |g| g.id);
        Card { id: self.id(), box_id: self.who.box_id(), name: name.into(), group, others: self.group().is_some() }
    }

    /// Before a pairing: an identity that is out of a group is out for good.
    pub fn prepare(&mut self) -> std::io::Result<()> {
        if self.state.gone.take().is_some() {
            self.who = Identity::new();
            self.state = State::default();
            write(&self.dir.join("key"), &*self.who.seed(), 0o600)?;
            self.save()?;
        }
        Ok(())
    }

    pub fn consent(&self, group: &Short) -> Vec<u8> {
        crate::group::consent_to_serve(&self.who, group)
    }

    /// Goes to work for the group of `host`.
    pub fn serve(&mut self, host: &Card, words: &[u8]) -> Result<(), Refused> {
        let (id, ops): (Short, Vec<Op>) = decode(words)?;
        if id != host.group || self.group().is_some_and(|g| g.id != id) {
            return Err(Refused::Group);
        }
        let mut g = Group::of(&ops)?;
        if let Some(old) = self.group() {
            g.learn(old.ops())?;
        }
        if g.id != id || !g.is_server(&self.id()) || !g.has(&host.id) {
            return Err(Refused::Stranger);
        }
        self.state.group = Some(g);
        self.keep();
        Ok(())
    }

    /// Leaves the group and deletes everything of it. The computers hear it when one of
    /// them calls.
    pub fn leave(&mut self, now: u64) {
        if let Some(mut g) = self.state.group.take() {
            g.step_down(&self.who);
            self.state.gone = Some((now, g.ops().to_vec()));
        }
        self.empty();
        self.keep();
    }

    /// Whether it left by itself and no computer knows yet.
    pub fn waits(&self) -> bool {
        self.state.gone.as_ref().is_some_and(|(_, ops)| !ops.is_empty())
    }

    /// `peer` heard that this server left.
    pub fn told(&mut self, peer: &Id) {
        if self.callers().1.contains(peer) {
            self.hush();
        }
    }

    fn hush(&mut self) {
        if let Some((_, ops)) = self.state.gone.as_mut().filter(|(_, ops)| !ops.is_empty()) {
            ops.clear();
            self.keep();
        }
    }

    fn empty(&mut self) {
        self.objects.clear();
        self.used = 0;
        self.state.envelopes.clear();
        self.state.out.clear();
        if let Err(e) = std::fs::remove_dir_all(self.dir.join("objects")) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("lite-sync-server: {}: {e}", self.dir.display());
            }
        }
    }

    /// Takes statements in. An error: this server is out, and has nothing of the group
    /// any more.
    pub fn learn(&mut self, ops: &[Op]) -> Result<(), Refused> {
        let me = self.id();
        let Some(g) = &mut self.state.group else { return Err(Refused::Group) };
        let before = g.roster();
        if !g.learn(ops)? {
            return Ok(());
        }
        let now = g.roster();
        if !now.servers.contains(&me) {
            // Who removed it tells the others.
            self.state.group = None;
            self.state.gone = Some((0, Vec::new()));
            self.empty();
            self.keep();
            return Err(Refused::Group);
        }
        let words = g.ops().to_vec();
        for id in now.removed.difference(&before.removed) {
            self.state.out.push((*id, words.clone()));
            self.state.envelopes.retain(|(to, _), e| to != id && e.by != *id);
            let theirs: Vec<Short> = self.objects.keys().filter(|(a, _)| a == id).map(|(_, s)| *s).collect();
            for s in theirs {
                self.drop_object(id, &s);
            }
            let _ = std::fs::remove_dir(self.dir.join("objects").join(id.to_string()));
        }
        let extra = self.state.out.len().saturating_sub(OUT_MAX);
        self.state.out.drain(..extra);
        self.keep();
        Ok(())
    }

    // ---------- an exchange ----------

    /// What `peer` is told first: everything, or what puts an end to it.
    pub fn greeting(&self, peer: &Id) -> Option<Vec<u8>> {
        let ops = match self.group().filter(|g| g.has(peer)) {
            Some(g) => g.ops().to_vec(),
            None => {
                let out = self.state.out.iter().find(|(id, _)| id == peer).map(|(_, ops)| ops);
                out.or(self.state.gone.as_ref().map(|(_, ops)| ops).filter(|ops| !ops.is_empty()))?.clone()
            }
        };
        Some(encode(&Greeting { v: V, ops }))
    }

    /// Takes what a computer of the group says. Nothing is taken from anybody else.
    pub fn take_greeting(&mut self, peer: &Id, b: &[u8]) -> Result<(), Refused> {
        if !self.group().is_some_and(|g| g.has(peer)) {
            return Err(Refused::Stranger);
        }
        let g: Greeting = decode(b)?;
        if g.v != V {
            return Err(Refused::Malformed);
        }
        self.learn(&g.ops)?;
        if self.group().is_some_and(|g| g.has(peer)) { Ok(()) } else { Err(Refused::Stranger) }
    }

    pub fn list(&self, peer: &Id, at: Option<u64>, about: &About) -> List {
        let then = |v: &Vec<Copy>| match at {
            None => v.last().copied(),
            Some(t) => v.iter().rev().find(|c| c.at <= t).copied(),
        };
        let items = self.objects.iter().filter_map(|((author, slot), v)| then(v).map(|c| Item { author: *author, slot: *slot, copy: c.copy, size: c.size })).take(ITEMS_MAX).collect();
        List {
            name: about.name.clone(),
            addrs: about.addrs.clone(),
            public: about.public.clone(),
            relay: about.relay.clone(),
            used: self.used,
            limit: self.limits.bytes,
            days: self.limits.days,
            envelopes: self.state.envelopes.iter().filter(|((to, _), _)| to == peer).map(|(_, e)| e.clone()).collect(),
            has: self.state.envelopes.keys().copied().collect(),
            items,
        }
    }

    fn path(&self, author: &Id, slot: &Short, c: &Copy) -> PathBuf {
        self.dir.join("objects").join(author.to_string()).join(slot.to_string()).join(format!("{}-{}", c.copy, c.at))
    }

    pub fn blob(&self, author: &Id, slot: &Short, copy: u64) -> Option<Vec<u8>> {
        let c = self.objects.get(&(*author, *slot))?.iter().find(|c| c.copy == copy)?;
        std::fs::read(self.path(author, slot, c)).ok()
    }

    pub fn take_put(&mut self, peer: &Id, put: &Put) -> Result<(), Refused> {
        if !put.ops.is_empty() {
            self.learn(&put.ops)?;
        }
        let g = self.group().filter(|g| g.has(peer)).ok_or(Refused::Stranger)?;
        let members = g.roster().members;
        for e in &put.envelopes {
            if e.group != g.id || e.by != *peer || !members.contains_key(&e.to) {
                return Err(Refused::Stranger);
            }
            e.check()?;
        }
        for e in &put.envelopes {
            self.state.envelopes.insert((e.to, e.key), e.clone());
            let mut of: Vec<(u32, Short)> = self.state.envelopes.iter().filter(|((to, _), _)| *to == e.to).map(|((_, k), e)| (e.epoch, *k)).collect();
            of.sort();
            for (_, k) in of.iter().take(of.len().saturating_sub(KEYS)) {
                self.state.envelopes.remove(&(e.to, *k));
            }
        }
        for s in &put.drop {
            self.drop_object(peer, s);
        }
        if !put.envelopes.is_empty() {
            self.save().map_err(|_| Refused::Malformed)?;
        }
        Ok(())
    }

    /// Keeps a document of `peer`. `false`: there is no room for it.
    pub fn take_blob(&mut self, peer: &Id, b: &[u8], now: u64) -> Result<bool, Refused> {
        if b.len() > SEALED_MAX {
            return Err(Refused::Malformed);
        }
        let blob: Blob = decode(b)?;
        blob.check()?;
        let h = &blob.head;
        let group = self.group().filter(|g| g.has(peer)).ok_or(Refused::Stranger)?;
        if h.group != group.id {
            return Err(Refused::Group);
        }
        if h.author != *peer {
            return Err(Refused::Stranger);
        }
        let at = (h.author, h.slot);
        let last = self.objects.get(&at).and_then(|v| v.last()).copied();
        if last.is_some_and(|l| h.copy <= l.copy) {
            return Err(Refused::Replayed);
        }
        if last.is_none() && (self.objects.len() >= ITEMS_MAX || self.objects.keys().filter(|(a, _)| a == peer).count() >= SLOTS_MAX) {
            return Ok(false);
        }
        self.purge(now);
        let size = b.len() as u64;
        while self.used + size > self.limits.bytes {
            if !self.drop_oldest() {
                return Ok(false);
            }
        }
        // (A clock that went back must not make a copy older than the one it replaces.)
        let new = Copy { copy: h.copy, at: last.map_or(now, |l| now.max(l.at)), size: b.len() as u32 };
        if let Err(e) = write(&self.path(&at.0, &at.1, &new), b, 0o600) {
            eprintln!("lite-sync-server: {}: {e}", self.dir.display());
            return Ok(false);
        }
        self.used += size;
        self.objects.entry(at).or_default().push(new);
        // Of each day one copy is kept, the last.
        if let Some(l) = last.filter(|l| self.limits.days == 0 || l.at / DAY == new.at / DAY) {
            self.drop_copy(&at, l.copy);
        }
        Ok(true)
    }

    fn drop_copy(&mut self, at: &(Id, Short), copy: u64) {
        let Some(v) = self.objects.get_mut(at) else { return };
        let Some(i) = v.iter().position(|c| c.copy == copy) else { return };
        let c = v.remove(i);
        if v.is_empty() {
            self.objects.remove(at);
        }
        self.used = self.used.saturating_sub(u64::from(c.size));
        let path = self.path(&at.0, &at.1, &c);
        let _ = std::fs::remove_file(&path);
        // (Only when nothing is left in it.)
        let _ = path.parent().map(std::fs::remove_dir);
    }

    fn drop_object(&mut self, author: &Id, slot: &Short) {
        let at = (*author, *slot);
        for c in self.objects.get(&at).cloned().unwrap_or_default() {
            self.drop_copy(&at, c.copy);
        }
    }

    /// Copies that were replaced longer ago than [`Limits::days`] go.
    pub fn purge(&mut self, now: u64) {
        if self.state.gone.as_ref().is_some_and(|(at, _)| now > at.saturating_add(GOODBYE)) {
            self.hush();
        }
        let before = now.saturating_sub(u64::from(self.limits.days) * DAY);
        let old: Vec<((Id, Short), u64)> = self.objects.iter().flat_map(|(at, v)| v.windows(2).filter(|w| w[1].at < before).map(|w| (*at, w[0].copy))).collect();
        for (at, copy) in old {
            self.drop_copy(&at, copy);
        }
    }

    /// Makes room: the copy that was replaced first goes first; one in use never.
    fn drop_oldest(&mut self) -> bool {
        let old = self.objects.iter().flat_map(|(at, v)| v.windows(2).map(|w| (w[1].at, *at, w[0].copy))).min();
        match old {
            Some((_, at, copy)) => {
                self.drop_copy(&at, copy);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shelf::Done;
    use crate::store::{Store, Taken};

    const NOW: u64 = 1_900_000_000_000;

    struct Pc {
        s: Store,
        dir: tempfile::TempDir,
        on: BTreeSet<String>,
    }

    fn pc() -> Pc {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("lite/themes")).unwrap();
        let s = Store::open(&dir.path().join("sync"), &dir.path().join("lite"), &dir.path().join("browser.db")).unwrap();
        Pc { s, dir, on: ["settings".to_string(), "themes".to_string()].into() }
    }

    impl Pc {
        fn put(&mut self, t: &str, now: u64) {
            std::fs::write(self.dir.path().join("lite/settings.conf"), t).unwrap();
            self.s.scan(&self.on, now);
        }
        fn text(&self) -> String {
            std::fs::read_to_string(self.dir.path().join("lite/settings.conf")).unwrap_or_default()
        }
    }

    struct Shop {
        d: Depot,
        dir: tempfile::TempDir,
    }

    fn shop(bytes: u64, days: u32) -> Shop {
        let dir = tempfile::tempdir().unwrap();
        Shop { d: Depot::open(dir.path(), Limits { bytes, days }).unwrap(), dir }
    }

    fn hire(a: &mut Pc, s: &mut Shop) {
        s.d.prepare().unwrap();
        let consent = s.d.consent(&a.s.group().id);
        let w = a.s.admit_server(&s.d.card("Attic"), consent, NOW).unwrap();
        s.d.serve(&a.s.card("A"), &w).unwrap();
    }

    fn pair(a: &mut Pc, b: &mut Pc) {
        let (host, consent) = (a.s.card("A"), b.s.consent(&a.s.group().id));
        let w = a.s.admit(&b.s.card("B"), consent).unwrap();
        b.s.join(&host, &w).unwrap();
    }

    /// A whole visit, as lite-sync-net does it over the network.
    fn visit(a: &mut Pc, s: &mut Shop, now: u64) -> Result<(Taken, usize, Done), Refused> {
        let (me, server) = (a.s.id(), s.d.id());
        let theirs = s.d.greeting(&me).ok_or(Refused::Stranger)?;
        s.d.take_greeting(&me, &a.s.hello())?;
        a.s.take_greeting(&server, &theirs, now)?;
        let list = s.d.list(&me, None, &About { name: "Attic".into(), addrs: vec!["192.168.1.9:7685".into()], ..About::default() });
        let want = a.s.shelf_list(&server, &list, &a.on, now);
        let blobs: Vec<Vec<u8>> = want.items.iter().filter_map(|(a, slot, c)| s.d.blob(a, slot, *c)).collect();
        let taken = a.s.shelf_take(&server, &want, &blobs, &a.on, now)?;
        let (put, blobs) = a.s.shelf_put(&server, &list, &a.on);
        s.d.take_put(&me, &put)?;
        let mut done = Done::default();
        for b in &blobs {
            if !s.d.take_blob(&me, &b.bytes, now)? {
                done.full = true;
                break;
            }
            done.stored += 1;
        }
        a.s.shelf_done(&server, &blobs, done);
        Ok((taken, blobs.len(), done))
    }

    /// Every byte the server has on its disk.
    fn all_of(dir: &Path) -> Vec<u8> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                out.extend(all_of(&e.path()));
            } else {
                out.extend(std::fs::read(e.path()).unwrap());
            }
            out.extend(e.file_name().into_encoded_bytes());
        }
        out
    }

    #[test]
    fn two_computers_never_on_together_meet_on_the_server() {
        let (mut a, mut b, mut s) = (pc(), pc(), shop(1 << 20, 30));
        pair(&mut a, &mut b);
        hire(&mut a, &mut s);
        a.put("dock=0\n", NOW);
        let (_, given, done) = visit(&mut a, &mut s, NOW).unwrap();
        assert!(given > 0 && done.stored as usize == given);
        // b learns of the server from a's statements (here: told by hand), then calls it.
        b.s.take_news(a.s.group().ops(), NOW).unwrap();
        let (taken, ..) = visit(&mut b, &mut s, NOW + 1).unwrap();
        assert!(taken.touched.settings && b.text().contains("dock=0"));
        assert_eq!(b.s.about(&s.d.id()).name, "Attic");
        b.put("dock=0\ngap=7\n", NOW + 2);
        visit(&mut b, &mut s, NOW + 3).unwrap();
        visit(&mut a, &mut s, NOW + 4).unwrap();
        assert!(a.text().contains("gap=7"));
        // Nothing left to say: nothing is sent, and nobody repeats what is there.
        for p in [&mut a, &mut b] {
            let (t, given, _) = visit(p, &mut s, NOW + 5).unwrap();
            assert!(!t.changed && given == 0);
        }
        // Also after everybody started again.
        s.d = Depot::open(s.dir.path(), s.d.limits()).unwrap();
        assert_eq!(visit(&mut a, &mut s, NOW + 6).unwrap().1, 0);
        assert!(s.d.used() > 0);
    }

    #[test]
    fn the_server_reads_nothing_and_can_change_nothing() {
        let (mut a, mut b, mut s) = (pc(), pc(), shop(1 << 20, 30));
        pair(&mut a, &mut b);
        hire(&mut a, &mut s);
        b.s.take_news(a.s.group().ops(), NOW).unwrap();
        a.put("window_menu=single\npinned=secret-app\n", NOW);
        visit(&mut a, &mut s, NOW).unwrap();
        let bytes = all_of(s.dir.path());
        let key = *a.s.group().key().unwrap().secret();
        for word in [&b"window_menu"[..], b"secret-app", b"settings", b"pinned", &key] {
            assert!(!bytes.windows(word.len()).any(|w| w == word));
        }
        assert!(s.d.group().unwrap().keys().next().is_none());
        // One byte of a document changed on its disk: b takes nothing of it.
        let (at, v) = s.d.objects.iter().next().map(|(k, v)| (*k, v.clone())).unwrap();
        let path = s.d.path(&at.0, &at.1, &v[0]);
        let good = std::fs::read(&path).unwrap();
        let mut bad = good.clone();
        let mid = bad.len() / 2;
        bad[mid] ^= 1;
        std::fs::write(&path, &bad).unwrap();
        assert!(visit(&mut b, &mut s, NOW + 1).is_err() && b.text().is_empty());
        std::fs::write(&path, &good).unwrap();
        // A document put in the place of another is refused too.
        let list = s.d.list(&b.s.id(), None, &About::default());
        let server = s.d.id();
        let mut want = b.s.shelf_list(&server, &list, &b.on, NOW);
        want.items.iter_mut().for_each(|i| i.2 += 1);
        assert_eq!(b.s.shelf_take(&server, &want, &[good], &b.on, NOW), Err(Refused::Malformed));
        assert!(visit(&mut b, &mut s, NOW + 2).is_ok() && b.text().contains("single"));
    }

    #[test]
    fn an_old_copy_brings_nothing_back_and_one_held_back_is_no_harm() {
        let (mut a, mut b, mut s) = (pc(), pc(), shop(1 << 20, 30));
        pair(&mut a, &mut b);
        hire(&mut a, &mut s);
        b.s.take_news(a.s.group().ops(), NOW).unwrap();
        a.put("gap=1\n", NOW);
        visit(&mut a, &mut s, NOW).unwrap();
        visit(&mut b, &mut s, NOW).unwrap();
        a.put("gap=2\n", NOW + DAY);
        visit(&mut a, &mut s, NOW + DAY).unwrap();
        visit(&mut b, &mut s, NOW + DAY).unwrap();
        assert!(b.text().contains("gap=2"));
        // The server lists yesterday's copies as the ones in use.
        let list = s.d.list(&b.s.id(), Some(NOW + 1), &About::default());
        let server = s.d.id();
        let want = b.s.shelf_list(&server, &list, &b.on, NOW + DAY);
        let blobs: Vec<Vec<u8>> = want.items.iter().filter_map(|(a, slot, c)| s.d.blob(a, slot, *c)).collect();
        let t = b.s.shelf_take(&server, &want, &blobs, &b.on, NOW + DAY).unwrap();
        assert!(!t.changed && b.text().contains("gap=2"));
        // It says it has nothing: b gives everything again, and has lost nothing.
        let none = List { items: vec![], ..list };
        b.s.shelf_list(&server, &none, &b.on, NOW + DAY);
        assert!(!b.s.shelf_put(&server, &none, &b.on).1.is_empty() && b.text().contains("gap=2"));
    }

    #[test]
    fn only_computers_of_the_group_and_each_for_itself() {
        let (mut a, mut b, mut x, mut s) = (pc(), pc(), pc(), shop(1 << 20, 30));
        pair(&mut a, &mut b);
        hire(&mut a, &mut s);
        // Somebody outside is told nothing and heard in nothing.
        assert!(s.d.greeting(&x.s.id()).is_none());
        assert_eq!(s.d.take_greeting(&x.s.id(), &x.s.hello()), Err(Refused::Stranger));
        assert_eq!(s.d.take_put(&x.s.id(), &Put::default()), Err(Refused::Stranger));
        a.put("dock=0\n", NOW);
        b.s.take_news(a.s.group().ops(), NOW).unwrap();
        // b hands in a's document as its own, a stranger's, and one of another group.
        let list = s.d.list(&a.s.id(), None, &About::default());
        let (_, blobs) = a.s.shelf_put(&s.d.id(), &list, &a.on);
        assert_eq!(s.d.take_blob(&b.s.id(), &blobs[0].bytes, NOW), Err(Refused::Stranger));
        let mut other = shop(1 << 20, 30);
        hire(&mut x, &mut other);
        x.put("dock=1\n", NOW);
        let empty = other.d.list(&x.s.id(), None, &About::default());
        let (_, theirs) = x.s.shelf_put(&other.d.id(), &empty, &x.on);
        assert!(s.d.take_blob(&x.s.id(), &theirs[0].bytes, NOW).is_err());
        assert_eq!(s.d.take_blob(&a.s.id(), &theirs[0].bytes, NOW), Err(Refused::Group));
        assert!(s.d.take_blob(&a.s.id(), &[7; 300], NOW).is_err() && s.d.take_blob(&a.s.id(), &vec![0; SEALED_MAX + 1], NOW).is_err());
        assert_eq!(s.d.used(), 0);
        assert_eq!(s.d.take_blob(&a.s.id(), &blobs[0].bytes, NOW), Ok(true));
        assert_eq!(s.d.take_blob(&a.s.id(), &blobs[0].bytes, NOW), Err(Refused::Replayed));
        // It works for one group.
        let (mut y, card) = (pc(), s.d.card("Attic"));
        let w = y.s.admit_server(&card, s.d.consent(&y.s.group().id), NOW).unwrap();
        assert_eq!(s.d.serve(&y.s.card("Y"), &w), Err(Refused::Group));
    }

    #[test]
    fn a_removed_computer_loses_its_place_and_reads_nothing_later() {
        let (mut a, mut b, mut c, mut s) = (pc(), pc(), pc(), shop(1 << 20, 30));
        pair(&mut a, &mut b);
        pair(&mut a, &mut c);
        hire(&mut a, &mut s);
        for p in [&mut b, &mut c] {
            p.s.take_news(a.s.group().ops(), NOW).unwrap();
        }
        c.put("dock=0\n", NOW);
        visit(&mut c, &mut s, NOW).unwrap();
        visit(&mut a, &mut s, NOW).unwrap();
        let idc = c.s.id();
        a.s.remove(idc, NOW + 1);
        a.put("dock=0\ngap=9\n", NOW + 1);
        visit(&mut a, &mut s, NOW + 2).unwrap();
        // Its documents are gone, what it knew is put there anew by who stays, and what it
        // hears is only that it is out.
        assert!(s.d.objects.keys().all(|(author, _)| *author != idc));
        assert!(!s.d.callers().0.contains(&idc) && s.d.callers().1.contains(&idc));
        assert_eq!(s.d.take_greeting(&idc, &c.s.hello()), Err(Refused::Stranger));
        let words: Greeting = decode(&s.d.greeting(&idc).unwrap()).unwrap();
        c.s.take_news(&words.ops, NOW + 3).unwrap();
        assert!(c.s.id() != idc && c.s.others().is_empty());
        assert!(visit(&mut c, &mut s, NOW + 3).is_err() && !c.text().contains("gap"));
        // b was away all the time: the new key waits for it there.
        visit(&mut b, &mut s, NOW + 4).unwrap();
        assert!(b.text().contains("gap=9") && !b.s.is_member(&idc));
    }

    #[test]
    fn a_server_that_is_out_keeps_nothing() {
        let (mut a, mut s) = (pc(), shop(1 << 20, 30));
        hire(&mut a, &mut s);
        a.put("dock=0\n", NOW);
        visit(&mut a, &mut s, NOW).unwrap();
        let (server, key) = (s.d.id(), a.s.group().key().unwrap().id);
        a.s.remove(server, NOW + 1);
        assert_eq!(a.s.goodbyes(), [(server, vec!["192.168.1.9:7685".to_string()])]);
        assert_eq!(a.s.group().key().unwrap().id, key);
        assert_eq!(s.d.take_greeting(&a.s.id(), &a.s.farewell(&server).unwrap()), Err(Refused::Group));
        assert!(s.d.used() == 0 && s.d.group().is_none() && !s.dir.path().join("objects").exists());
        // Who removed it tells the others: it lets nobody in any more.
        assert!(s.d.callers() == Default::default() && !s.d.waits() && s.d.greeting(&a.s.id()).is_none());
        a.s.told(&server);
        assert!(a.s.goodbyes().is_empty());
        // Paired again it is somebody else. Then it goes by its own word, which a hears.
        hire(&mut a, &mut s);
        assert_ne!(s.d.id(), server);
        visit(&mut a, &mut s, NOW + 2).unwrap();
        s.d.leave(NOW + 2);
        s.d = Depot::open(s.dir.path(), s.d.limits()).unwrap();
        s.d.purge(NOW + 29 * DAY);
        assert!(s.d.waits() && s.d.callers().1.contains(&a.s.id()));
        let words: Greeting = decode(&s.d.greeting(&a.s.id()).unwrap()).unwrap();
        a.s.take_news(&words.ops, NOW + 3).unwrap();
        assert!(a.s.servers().is_empty() && a.text().contains("dock=0"));
        // One who knows is enough; and it does not wait for ever.
        s.d.told(&a.s.id());
        assert!(!s.d.waits() && s.d.callers().1.is_empty());
        hire(&mut a, &mut s);
        s.d.leave(NOW);
        s.d.purge(NOW + 31 * DAY);
        assert!(!s.d.waits() && s.d.callers().1.is_empty());
    }

    #[test]
    fn old_copies_stay_for_a_while_and_give_way_to_new_ones() {
        let (mut a, mut s) = (pc(), shop(1 << 20, 30));
        hire(&mut a, &mut s);
        for (i, gap) in [1, 2, 3, 4].into_iter().enumerate() {
            // Two on the first day, then one a day.
            let now = NOW + (i as u64).saturating_sub(1) * DAY + i as u64;
            a.put(&format!("gap={gap}\n"), now);
            visit(&mut a, &mut s, now).unwrap();
        }
        let copies = |s: &Shop| s.d.objects.values().map(Vec::len).max().unwrap();
        assert_eq!(copies(&s), 3);
        // As it was on the first day.
        let list = s.d.list(&a.s.id(), Some(NOW + 10), &About::default());
        let blobs: Vec<Vec<u8>> = list.items.iter().filter_map(|i| s.d.blob(&i.author, &i.slot, i.copy)).collect();
        a.s.restore("settings", &blobs, NOW + 3 * DAY).unwrap().unwrap();
        assert!(a.text().contains("gap=2"));
        s.d.purge(NOW + 31 * DAY + 10);
        assert_eq!(copies(&s), 2);
        s.d.purge(NOW + 90 * DAY);
        assert_eq!(copies(&s), 1);
    }

    #[test]
    fn a_full_server_says_so_and_keeps_what_is_in_use() {
        let (mut a, mut s) = (pc(), shop(5000, 30));
        hire(&mut a, &mut s);
        a.on.remove("themes");
        a.put("gap=1\n", NOW);
        visit(&mut a, &mut s, NOW).unwrap();
        let first = s.d.used();
        // The next day's copies push yesterday's out.
        for d in 1..6 {
            a.put(&format!("gap={d}\n"), NOW + d * DAY);
            let (_, _, done) = visit(&mut a, &mut s, NOW + d * DAY).unwrap();
            assert!(!done.full && s.d.used() <= 5000);
        }
        s.d.limits.bytes = first / 2;
        a.put("gap=30\n", NOW + 7 * DAY);
        let (_, _, done) = visit(&mut a, &mut s, NOW + 7 * DAY).unwrap();
        assert!(done.full && a.s.room(&s.d.id()).full && s.d.used() > 0);
        // Room again: it is given again.
        s.d.limits.bytes = 1 << 20;
        let (_, given, done) = visit(&mut a, &mut s, NOW + 8 * DAY).unwrap();
        assert!(given > 0 && !done.full && !a.s.room(&s.d.id()).full);
    }

    #[test]
    fn a_recovery_code_opens_what_the_server_has() {
        let (mut a, mut s) = (pc(), shop(1 << 20, 30));
        hire(&mut a, &mut s);
        let first = a.s.new_paper(NOW).unwrap();
        let paper = a.s.new_paper(NOW + 1).unwrap();
        a.put("gap=13\n", NOW + 2);
        visit(&mut a, &mut s, NOW + 2).unwrap();
        assert!(a.s.others().is_empty() && a.s.papers().len() == 1);
        // a is lost. The code is a member of the group, and calls as one.
        let get = |s: &Shop, id: &Id| {
            let g: Greeting = decode(&s.d.greeting(id).unwrap()).unwrap();
            (g.ops, s.d.list(id, None, &About::default()).envelopes)
        };
        let mut n = pc();
        let (ops, env) = get(&s, &paper.identity().id());
        let g = n.s.recovered(&paper.identity(), &ops, &env).unwrap();
        let new = Put { ops: g.ops().to_vec(), ..Put::default() };
        s.d.take_put(&paper.identity().id(), &new).unwrap();
        n.s.adopt(g);
        visit(&mut n, &mut s, NOW + 3).unwrap();
        assert!(n.text().contains("gap=13"));
        // The code before it opens nothing; nor does one that is made up, nor another's.
        assert!(!s.d.callers().0.contains(&first.identity().id()));
        assert!(n.s.recovered(&first.identity(), &ops, &env).is_err());
        assert!(n.s.recovered(&Paper::new().identity(), &ops, &env).is_err());
        // Taken back, it is worth nothing for what comes after.
        n.s.drop_papers(NOW + 4);
        n.put("gap=14\n", NOW + 5);
        visit(&mut n, &mut s, NOW + 5).unwrap();
        assert!(!s.d.callers().0.contains(&paper.identity().id()));
        assert!(env.iter().all(|e| n.s.group().key().unwrap().id != e.key));
    }

    use crate::paper::Paper;
}
