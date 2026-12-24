//! The group: which computers belong together, and the keys only they hold.
//!
//! Membership is a set of signed statements ([`Op`]): one founds the group, one adds a
//! computer (with its own consent), one removes it. The set is all there is: computers
//! that have the same statements agree on the members, in whatever order they came.
//!
//! - A removal is for good: that key never comes back. The computer itself may, paired
//!   again as a new one.
//! - A removal counts whoever in the group made it, and a computer added by a removed
//!   one counts only when whoever removed it knew of it. When in doubt somebody is out:
//!   pairing again costs a minute, a stranger in the group costs everything.
//!
//! A server ([`Act::Serve`]) belongs to the group and is no computer of it: it keeps the
//! sealed documents and is never given a key, nothing it says about others counts, and it
//! can only take itself out. An identity that ever was a server cannot be a computer.
//!
//! The documents are sealed with the group's key. There can be several ([`GroupKey`]):
//! a removal makes a new one, two removals at the same time make two. A key is used for
//! writing only when every computer removed so far was removed already when the key was
//! made, so none of them was ever given it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::crypto::{derive, encode, hash, random, seal_to, verify, Identity, Refused};
use crate::id::{Id, Short};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Act {
    Found { nonce: Short, box_id: Id },
    /// `consent` is the new computer's signature on joining this group.
    Add { id: Id, box_id: Id, consent: Vec<u8> },
    /// `seen` names the statements of the removed computer its remover knew.
    Remove { id: Id, seen: Vec<Id> },
    /// `id` keeps the group's sealed documents. `consent` is its signature on that, made
    /// for another purpose than a computer's: one cannot be passed off as the other.
    Serve { id: Id, box_id: Id, consent: Vec<u8> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Op {
    pub group: Short,
    pub by: Id,
    pub act: Act,
    sig: Vec<u8>,
}

/// The most statements a group keeps, and computers it has.
const OPS_MAX: usize = 512;
pub const MEMBERS_MAX: usize = 32;
pub const SERVERS_MAX: usize = 4;
/// Old keys kept, for documents of computers that have not heard of a new one yet.
const KEYS_MAX: usize = 12;

impl Op {
    fn new(who: &Identity, group: Short, act: Act) -> Op {
        let mut op = Op { group, by: who.id(), act, sig: Vec::new() };
        op.sig = who.sign("group", &op.body());
        op
    }

    fn body(&self) -> Vec<u8> {
        encode(&(&self.group, &self.by, &self.act))
    }

    /// Its name: of what it says, not of the signature.
    fn name(&self) -> Id {
        Id(hash("statement", &[&self.body()]))
    }

    fn check(&self) -> Result<(), Refused> {
        verify(&self.by, "group", &self.body(), &self.sig)?;
        match &self.act {
            Act::Found { nonce, box_id } if self.group != group_id(&self.by, nonce, box_id) => Err(Refused::Group),
            Act::Add { id, box_id, consent } => verify(id, "join", &encode(&(&self.group, box_id)), consent),
            Act::Serve { id, box_id, consent } => verify(id, "serve", &encode(&(&self.group, box_id)), consent),
            Act::Remove { seen, .. } if seen.len() > OPS_MAX => Err(Refused::Malformed),
            _ => Ok(()),
        }
    }
}

/// The founder is in the group's name: nobody else can found the same one.
fn group_id(founder: &Id, nonce: &Short, box_id: &Id) -> Short {
    let h = hash("found", &[&founder.0, &nonce.0, &box_id.0]);
    Short(h[..16].try_into().expect("sixteen"))
}

/// A computer's word that it joins `group`.
pub fn consent(who: &Identity, group: &Short) -> Vec<u8> {
    who.sign("join", &encode(&(group, who.box_id())))
}

/// A server's word that it keeps the documents of `group`.
pub fn consent_to_serve(who: &Identity, group: &Short) -> Vec<u8> {
    who.sign("serve", &encode(&(group, who.box_id())))
}

/// One of the group's keys, as each computer keeps it.
#[derive(Clone, Serialize, Deserialize)]
pub struct GroupKey {
    pub id: Short,
    pub epoch: u32,
    /// Who was removed when it was made.
    without: BTreeSet<Id>,
    secret: Zeroizing<[u8; 32]>,
}

impl GroupKey {
    pub fn secret(&self) -> &[u8; 32] {
        &self.secret
    }
}

fn key_id(secret: &[u8; 32]) -> Short {
    Short(derive(secret, "name of the key")[..16].try_into().expect("sixteen"))
}

/// A key of the group on its way to one computer: sealed for it, signed by the giver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub group: Short,
    pub key: Short,
    pub epoch: u32,
    without: BTreeSet<Id>,
    pub to: Id,
    pub by: Id,
    sealed: Vec<u8>,
    sig: Vec<u8>,
}

impl Envelope {
    /// Made by who it says? (What a server that carries it can ask.)
    pub fn check(&self) -> Result<(), Refused> {
        if self.sealed.len() > 256 || self.without.len() > OPS_MAX {
            return Err(Refused::Malformed);
        }
        verify(&self.by, "key", &self.body(), &self.sig)
    }

    fn body(&self) -> Vec<u8> {
        encode(&(&self.group, &self.key, self.epoch, &self.without, &self.to, &self.by, &self.sealed))
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Group {
    pub id: Short,
    ops: Vec<Op>,
    keys: Vec<GroupKey>,
}

/// What the statements say.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Roster {
    /// The members and where keys are sealed to for each.
    pub members: BTreeMap<Id, Id>,
    pub removed: BTreeSet<Id>,
    /// Who keeps the documents, and who did and is out. Neither ever had a key.
    pub servers: BTreeSet<Id>,
    pub dismissed: BTreeSet<Id>,
}

impl Roster {
    /// Computers and servers that are out.
    pub fn is_out(&self, id: &Id) -> bool {
        self.removed.contains(id) || self.dismissed.contains(id)
    }
}

/// Who was ever a computer of the group, removed or not.
fn ever(ops: &[Op]) -> BTreeSet<Id> {
    let mut ever = BTreeSet::new();
    for op in ops {
        if let Act::Found { .. } = op.act {
            ever.insert(op.by);
        }
    }
    loop {
        let before = ever.len();
        for op in ops {
            if let (Act::Add { id, .. }, true) = (&op.act, ever.contains(&op.by)) {
                ever.insert(*id);
            }
        }
        if ever.len() == before {
            return ever;
        }
    }
}

/// Who was ever made a server by a computer of the group.
fn served(ops: &[Op], ever: &BTreeSet<Id>) -> BTreeSet<Id> {
    ops.iter()
        .filter(|o| ever.contains(&o.by))
        .filter_map(|o| match &o.act {
            Act::Serve { id, .. } => Some(*id),
            _ => None,
        })
        .collect()
}

/// Members and removed computers according to `ops`, in any order.
fn roster(ops: &[Op]) -> Roster {
    let ever = ever(ops);
    let served = served(ops, &ever);
    let removals: Vec<(&Id, &Vec<Id>)> = ops
        .iter()
        .filter_map(|o| match &o.act {
            // A server takes out itself and nobody else.
            Act::Remove { id, seen } if ever.contains(&o.by) || (o.by == *id && served.contains(id)) => Some((id, seen)),
            _ => None,
        })
        .collect();
    let out: BTreeSet<Id> = removals.iter().map(|(id, _)| **id).collect();
    let (dismissed, removed): (BTreeSet<Id>, BTreeSet<Id>) = out.into_iter().partition(|id| served.contains(id));
    let mut members = BTreeMap::new();
    for op in ops {
        if let Act::Found { box_id, .. } = op.act {
            members.insert(op.by, box_id);
        }
    }
    // An addition by a computer that is out now: only when all its removers knew of it.
    let stands = |op: &Op| {
        let name = op.name();
        removals.iter().filter(|(id, _)| **id == op.by).all(|(_, seen)| seen.contains(&name))
    };
    let adds: Vec<&Op> = ops.iter().filter(|o| matches!(o.act, Act::Add { .. }) && stands(o)).collect();
    loop {
        let before = members.len();
        for op in &adds {
            if let (Act::Add { id, box_id, .. }, true) = (&op.act, members.contains_key(&op.by)) {
                members.entry(*id).or_insert(*box_id);
            }
        }
        if members.len() == before {
            break;
        }
    }
    let mut servers = BTreeSet::new();
    for op in ops.iter().filter(|o| members.contains_key(&o.by) && !served.contains(&o.by) && stands(o)) {
        if let Act::Serve { id, .. } = &op.act {
            if !dismissed.contains(id) {
                servers.insert(*id);
            }
        }
    }
    members.retain(|id, _| !removed.contains(id) && !served.contains(id));
    Roster { members, removed, servers, dismissed }
}

impl Group {
    /// A new group with one computer in it.
    pub fn found(who: &Identity) -> Group {
        let nonce = Short(random());
        let id = group_id(&who.id(), &nonce, &who.box_id());
        let mut g = Group { id, ops: vec![Op::new(who, id, Act::Found { nonce, box_id: who.box_id() })], keys: Vec::new() };
        g.fresh_key();
        g
    }

    pub fn ops(&self) -> &[Op] {
        &self.ops
    }

    pub fn roster(&self) -> Roster {
        roster(&self.ops)
    }

    /// The group as somebody without a key knows it: a server, or the one that holds a
    /// recovery code before it is given its envelope.
    pub fn of(ops: &[Op]) -> Result<Group, Refused> {
        let id = ops.first().ok_or(Refused::Malformed)?.group;
        let mut g = Group { id, ops: Vec::new(), keys: Vec::new() };
        g.learn(ops)?;
        Ok(g)
    }

    /// Is `id` a computer of the group?
    pub fn has(&self, id: &Id) -> bool {
        self.roster().members.contains_key(id)
    }

    pub fn is_server(&self, id: &Id) -> bool {
        self.roster().servers.contains(id)
    }

    /// Did `id` go by itself?
    pub fn left(&self, id: &Id) -> bool {
        self.ops.iter().any(|o| o.by == *id && matches!(&o.act, Act::Remove { id: out, .. } if out == id))
    }

    fn fresh_key(&mut self) {
        let secret = Zeroizing::new(random());
        let epoch = self.keys.iter().map(|k| k.epoch).max().unwrap_or(0).saturating_add(1);
        self.keys.push(GroupKey { id: key_id(&secret), epoch, without: self.roster().removed, secret });
        self.trim();
    }

    fn trim(&mut self) {
        self.keys.sort_by_key(|k| (k.epoch, k.id));
        let extra = self.keys.len().saturating_sub(KEYS_MAX);
        self.keys.drain(..extra);
    }

    /// The key to write with: the newest that no removed computer has.
    pub fn key(&self) -> Option<&GroupKey> {
        let removed = self.roster().removed;
        self.keys.iter().rev().find(|k| removed.is_subset(&k.without))
    }

    /// Makes a key when there is none to write with. True when it did.
    pub fn renew(&mut self) -> bool {
        let needed = self.key().is_none();
        if needed {
            self.fresh_key();
        }
        needed
    }

    pub fn key_named(&self, id: &Short) -> Option<&GroupKey> {
        self.keys.iter().find(|k| k.id == *id)
    }

    pub fn keys(&self) -> impl Iterator<Item = &GroupKey> {
        self.keys.iter().rev()
    }

    pub fn add(&mut self, who: &Identity, id: Id, box_id: Id, consent: Vec<u8>) -> Result<(), Refused> {
        let r = self.roster();
        if r.is_out(&id) || r.servers.contains(&id) || !r.members.contains_key(&who.id()) || r.members.len() >= MEMBERS_MAX {
            return Err(Refused::Stranger);
        }
        let op = Op::new(who, self.id, Act::Add { id, box_id, consent });
        op.check()?;
        self.ops.push(op);
        Ok(())
    }

    /// Makes `id` a server of the group.
    pub fn serve(&mut self, who: &Identity, id: Id, box_id: Id, consent: Vec<u8>) -> Result<(), Refused> {
        let r = self.roster();
        if r.is_out(&id) || r.members.contains_key(&id) || !r.members.contains_key(&who.id()) || r.servers.len() >= SERVERS_MAX {
            return Err(Refused::Stranger);
        }
        let op = Op::new(who, self.id, Act::Serve { id, box_id, consent });
        op.check()?;
        self.ops.push(op);
        Ok(())
    }

    /// Removes a computer and makes the key it will not have. A server never had one.
    pub fn remove(&mut self, who: &Identity, id: Id) {
        if self.roster().is_out(&id) {
            return;
        }
        let seen = self.ops.iter().filter(|o| o.by == id).map(Op::name).collect();
        self.ops.push(Op::new(who, self.id, Act::Remove { id, seen }));
        self.renew();
    }

    /// A server goes by itself. It holds no key, so it makes none.
    pub fn step_down(&mut self, who: &Identity) {
        if self.is_server(&who.id()) {
            self.ops.push(Op::new(who, self.id, Act::Remove { id: who.id(), seen: Vec::new() }));
        }
    }

    /// Takes in statements from elsewhere. All must be sound, or none is taken. True
    /// when some were new.
    pub fn learn(&mut self, ops: &[Op]) -> Result<bool, Refused> {
        let known: BTreeSet<Id> = self.ops.iter().map(Op::name).collect();
        let mut new: BTreeMap<Id, &Op> = BTreeMap::new();
        for op in ops.iter().take(OPS_MAX + 1) {
            if op.group != self.id {
                return Err(Refused::Group);
            }
            let name = op.name();
            if !known.contains(&name) && !new.contains_key(&name) {
                op.check()?;
                new.insert(name, op);
            }
        }
        if ops.len() > OPS_MAX || self.ops.len() + new.len() > OPS_MAX {
            return Err(Refused::Malformed);
        }
        // Statements of nobody the group knows say nothing, and would only fill it up
        // until no removal fits any more.
        let mut all = self.ops.clone();
        all.extend(new.values().map(|o| (*o).clone()));
        let ever = ever(&all);
        let served = served(&all, &ever);
        let before = self.ops.len();
        all.retain(|o| ever.contains(&o.by) || (served.contains(&o.by) && matches!(&o.act, Act::Remove { id, .. } if *id == o.by)));
        self.ops = all;
        Ok(self.ops.len() > before)
    }

    /// Does `ops` prove that `id` is a member, going by this computer's own statements
    /// too? For one that somebody else added.
    pub fn vouched(&self, ops: &[Op], id: &Id) -> Result<Group, Refused> {
        let mut g = self.clone();
        g.learn(ops)?;
        if g.has(id) { Ok(g) } else { Err(Refused::Stranger) }
    }

    /// The key in use, for `to`. Never for one that is not a member.
    pub fn envelope(&self, who: &Identity, to: &Id) -> Option<Envelope> {
        let box_id = *self.roster().members.get(to)?;
        let k = self.key()?;
        let mut e = Envelope { group: self.id, key: k.id, epoch: k.epoch, without: k.without.clone(), to: *to, by: who.id(), sealed: seal_to(&box_id, &*k.secret), sig: Vec::new() };
        e.sig = who.sign("key", &e.body());
        Some(e)
    }

    /// Takes a key given by a member. True when it was new.
    pub fn take(&mut self, who: &Identity, e: &Envelope) -> Result<bool, Refused> {
        if e.group != self.id {
            return Err(Refused::Group);
        }
        if e.to != who.id() || !self.has(&e.by) {
            return Err(Refused::Stranger);
        }
        verify(&e.by, "key", &e.body(), &e.sig)?;
        if self.key_named(&e.key).is_some() {
            return Ok(false);
        }
        // A computer that writes u32::MAX here would leave no number for the next key.
        if e.without.len() > OPS_MAX || e.epoch > self.keys.last().map_or(0, |k| k.epoch).saturating_add(10_000) {
            return Err(Refused::Malformed);
        }
        let secret: Zeroizing<[u8; 32]> = Zeroizing::new(who.unseal(&e.sealed)?.as_slice().try_into().map_err(|_| Refused::Malformed)?);
        if key_id(&secret) != e.key {
            return Err(Refused::Malformed);
        }
        self.keys.push(GroupKey { id: e.key, epoch: e.epoch, without: e.without.clone(), secret });
        self.trim();
        Ok(true)
    }

    /// The group a new computer is let into: the statements must name it a member.
    pub fn join(who: &Identity, id: Short, ops: &[Op], e: &Envelope) -> Result<Group, Refused> {
        let mut g = Group { id, ops: Vec::new(), keys: Vec::new() };
        g.learn(ops)?;
        if !g.has(&who.id()) {
            return Err(Refused::Stranger);
        }
        g.take(who, e)?;
        Ok(g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{Blob, Head};

    /// `by` lets `new` into its group.
    fn admit(g: &mut Group, by: &Identity, new: &Identity) -> Group {
        g.add(by, new.id(), new.box_id(), consent(new, &g.id)).unwrap();
        Group::join(new, g.id, g.ops(), &g.envelope(by, &new.id()).unwrap()).unwrap()
    }

    /// `to` hears everything `from` knows, its key included.
    fn tell(from: &Group, a: &Identity, to: &mut Group, b: &Identity) {
        to.learn(from.ops()).unwrap();
        if let Some(e) = from.envelope(a, &b.id()) {
            to.take(b, &e).unwrap();
        }
    }

    fn write(g: &Group, who: &Identity, text: &str) -> Blob {
        let k = g.key().unwrap();
        Blob::seal(who, k.secret(), Head { v: 1, group: g.id, key: k.id, author: who.id(), slot: Short([1; 16]), copy: 1 }, text.as_bytes())
    }

    fn reads(g: &Group, b: &Blob) -> bool {
        g.keys().any(|k| b.open(k.secret()).is_ok())
    }

    #[test]
    fn computers_added_by_one_know_the_others() {
        let (a, b, c) = (Identity::new(), Identity::new(), Identity::new());
        let mut ga = Group::found(&a);
        let mut gb = admit(&mut ga, &a, &b);
        // b brings c in: a hears of it later, and until then c proves it.
        let gc = admit(&mut gb, &b, &c);
        assert!(!ga.has(&c.id()));
        assert!(ga.vouched(gc.ops(), &c.id()).unwrap().has(&c.id()));
        ga.learn(gc.ops()).unwrap();
        assert_eq!(ga.roster(), gc.roster());
        assert!(reads(&gc, &write(&ga, &a, "hello")));
    }

    #[test]
    fn a_removed_computer_reads_nothing_written_after() {
        let (a, b, c) = (Identity::new(), Identity::new(), Identity::new());
        let mut ga = Group::found(&a);
        let mut gb = admit(&mut ga, &a, &b);
        let mut gc = admit(&mut ga, &a, &c);
        gb.learn(ga.ops()).unwrap();
        let before = write(&ga, &a, "before");
        ga.remove(&a, c.id());
        let after = write(&ga, &a, "after");
        assert!(reads(&gc, &before), "what it received it keeps");
        assert!(!reads(&gc, &after));
        assert!(ga.envelope(&a, &c.id()).is_none());
        // It hears of the removal, and still gets no key.
        gc.learn(ga.ops()).unwrap();
        assert!(!reads(&gc, &after) && !gc.has(&c.id()));
        // The one that stays gets the new key and writes with it.
        tell(&ga, &a, &mut gb, &b);
        assert!(reads(&gb, &after) && !reads(&gc, &write(&gb, &b, "b")));
        // It does not come back with the same key, not even with its old consent.
        assert!(ga.add(&a, c.id(), c.box_id(), consent(&c, &ga.id)).is_err());
        assert!(ga.vouched(gc.ops(), &c.id()).is_err());
    }

    #[test]
    fn before_the_new_key_comes_nobody_writes_with_the_old_one() {
        let (a, b, c) = (Identity::new(), Identity::new(), Identity::new());
        let mut ga = Group::found(&a);
        let mut gb = admit(&mut ga, &a, &b);
        let gc = admit(&mut ga, &a, &c);
        ga.remove(&a, c.id());
        // b knows of the removal, but has no envelope yet: it makes a key itself.
        gb.learn(ga.ops()).unwrap();
        assert!(gb.key().is_none());
        assert!(gb.renew() && !gb.renew());
        assert!(!reads(&gc, &write(&gb, &b, "x")));
        tell(&gb, &b, &mut ga, &a);
        tell(&ga, &a, &mut gb, &b);
        assert_eq!(ga.key().unwrap().id, gb.key().unwrap().id);
    }

    #[test]
    fn two_removals_at_once_leave_a_key_neither_has() {
        let who: Vec<Identity> = (0..4).map(|_| Identity::new()).collect();
        let mut ga = Group::found(&who[0]);
        let mut gb = admit(&mut ga, &who[0], &who[1]);
        let (mut gx, mut gy) = (admit(&mut ga, &who[0], &who[2]), admit(&mut ga, &who[0], &who[3]));
        gb.learn(ga.ops()).unwrap();
        ga.remove(&who[0], who[2].id());
        gb.remove(&who[1], who[3].id());
        // Each new key reaches the other's victim, who is a member as far as they know.
        tell(&ga, &who[0], &mut gy, &who[3]);
        tell(&gb, &who[1], &mut gx, &who[2]);
        tell(&ga, &who[0], &mut gb, &who[1]);
        assert!(gb.renew());
        let secret = write(&gb, &who[1], "later");
        assert!(!reads(&gx, &secret) && !reads(&gy, &secret));
        assert_eq!(gb.roster().members.len(), 2);
    }

    #[test]
    fn a_stolen_computer_cannot_bring_in_another_after_its_removal() {
        let (a, b, m, evil) = (Identity::new(), Identity::new(), Identity::new(), Identity::new());
        let mut ga = Group::found(&a);
        let mut gb = admit(&mut ga, &a, &b);
        let mut gm = admit(&mut ga, &a, &m);
        let known = Identity::new();
        gb.learn(ga.ops()).unwrap();
        admit(&mut gm, &m, &known);
        ga.learn(gm.ops()).unwrap();
        ga.remove(&a, m.id());
        let ge = admit(&mut gm, &m, &evil);
        // b believes m until it hears of the removal; then evil is out with it.
        gb.learn(ge.ops()).unwrap();
        assert!(gb.has(&evil.id()));
        gb.learn(ga.ops()).unwrap();
        ga.learn(gb.ops()).unwrap();
        for g in [&ga, &gb] {
            assert!(!g.has(&evil.id()) && !g.has(&m.id()));
            assert!(g.has(&known.id()), "the one its remover knew of stays");
        }
        assert_eq!(ga.roster(), gb.roster());
    }

    #[test]
    fn the_order_statements_come_in_does_not_matter() {
        let who: Vec<Identity> = (0..5).map(|_| Identity::new()).collect();
        let mut g = Group::found(&who[0]);
        let mut g1 = admit(&mut g, &who[0], &who[1]);
        let g2 = admit(&mut g1, &who[1], &who[2]);
        g.learn(g2.ops()).unwrap();
        admit(&mut g, &who[0], &who[3]);
        g.remove(&who[0], who[1].id());
        let want = g.roster();
        assert_eq!(want.members.len(), 3);
        let n = g.ops().len();
        for turn in 0..n {
            for back in [false, true] {
                let mut ops = g.ops().to_vec();
                ops.rotate_left(turn);
                if back {
                    ops.reverse();
                }
                assert_eq!(roster(&ops), want);
            }
        }
    }

    #[test]
    fn forged_statements_are_refused_whole() {
        let (a, b, x) = (Identity::new(), Identity::new(), Identity::new());
        let mut g = Group::found(&a);
        let gb = admit(&mut g, &a, &b);
        // Without the newcomer's consent, by a stranger, of another group.
        assert!(g.clone().add(&a, x.id(), x.box_id(), consent(&b, &g.id)).is_err());
        assert!(g.clone().add(&x, x.id(), x.box_id(), consent(&x, &g.id)).is_err());
        assert_eq!(g.clone().learn(Group::found(&x).ops()), Err(Refused::Group));
        let mut ops = gb.ops().to_vec();
        ops[1].by = x.id();
        assert_eq!(g.clone().learn(&ops), Err(Refused::Signature));
        // A stranger's removal is kept as said, and moves nobody.
        let mut fake = g.clone();
        fake.ops.push(Op::new(&x, g.id, Act::Remove { id: a.id(), seen: vec![] }));
        g.learn(fake.ops()).unwrap();
        assert!(g.has(&a.id()) && g.has(&b.id()));
        // A key from a stranger, and one meant for somebody else.
        let mut e = g.envelope(&a, &b.id()).unwrap();
        assert_eq!(g.clone().take(&a, &e), Err(Refused::Stranger));
        e.epoch += 1;
        assert_eq!(gb.clone().take(&b, &e), Err(Refused::Signature));
    }

    fn hire(g: &mut Group, by: &Identity, s: &Identity) -> Group {
        g.serve(by, s.id(), s.box_id(), consent_to_serve(s, &g.id)).unwrap();
        Group::of(g.ops()).unwrap()
    }

    #[test]
    fn a_server_belongs_and_never_gets_the_key() {
        let (a, b, s) = (Identity::new(), Identity::new(), Identity::new());
        let mut ga = Group::found(&a);
        let key = ga.key().unwrap().id;
        let gs = hire(&mut ga, &a, &s);
        assert!(gs.is_server(&s.id()) && !gs.has(&s.id()) && gs.key().is_none());
        assert!(ga.envelope(&a, &s.id()).is_none());
        // Not even an envelope made for it by hand is taken by one, or from one.
        let gb = admit(&mut ga, &a, &b);
        assert!(gb.is_server(&s.id()));
        let mut e = ga.envelope(&a, &b.id()).unwrap();
        e.by = s.id();
        e.sig = s.sign("key", &e.body());
        assert_eq!(gb.clone().take(&b, &e), Err(Refused::Stranger));
        // It goes, and the group's key stays what it was: the server never had it.
        ga.remove(&a, s.id());
        assert!(!ga.is_server(&s.id()) && ga.roster().dismissed.contains(&s.id()) && ga.roster().removed.is_empty());
        assert_eq!(ga.key().unwrap().id, key);
        assert!(ga.serve(&a, s.id(), s.box_id(), consent_to_serve(&s, &ga.id)).is_err(), "for good");
    }

    #[test]
    fn a_server_cannot_add_or_remove_anybody_but_itself() {
        let (a, b, s, evil) = (Identity::new(), Identity::new(), Identity::new(), Identity::new());
        let mut ga = Group::found(&a);
        admit(&mut ga, &a, &b);
        let mut gs = hire(&mut ga, &a, &s);
        assert!(gs.add(&s, evil.id(), evil.box_id(), consent(&evil, &gs.id)).is_err());
        assert!(gs.serve(&s, evil.id(), evil.box_id(), consent_to_serve(&evil, &gs.id)).is_err());
        let g = gs.id;
        // Written by hand, with good signatures.
        for act in [
            Act::Add { id: evil.id(), box_id: evil.box_id(), consent: consent(&evil, &g) },
            Act::Serve { id: evil.id(), box_id: evil.box_id(), consent: consent_to_serve(&evil, &g) },
            Act::Remove { id: a.id(), seen: vec![] },
            Act::Remove { id: b.id(), seen: vec![] },
        ] {
            let before = ga.roster();
            assert_eq!(ga.learn(&[Op::new(&s, g, act)]), Ok(false));
            assert_eq!(ga.roster(), before);
        }
        gs.step_down(&s);
        ga.learn(gs.ops()).unwrap();
        assert!(!ga.is_server(&s.id()) && ga.roster().members.len() == 2);
    }

    #[test]
    fn a_server_is_no_computer_whatever_somebody_says() {
        let (a, b, s) = (Identity::new(), Identity::new(), Identity::new());
        let mut ga = Group::found(&a);
        // Its word to serve is no word to join.
        assert!(ga.clone().add(&a, s.id(), s.box_id(), consent_to_serve(&s, &ga.id)).is_err());
        assert!(ga.clone().serve(&a, s.id(), s.box_id(), consent(&s, &ga.id)).is_err());
        // Even with both words given it stays a server.
        let mut gb = admit(&mut ga, &a, &b);
        hire(&mut ga, &a, &s);
        gb.add(&b, s.id(), s.box_id(), consent(&s, &gb.id)).unwrap();
        ga.learn(gb.ops()).unwrap();
        gb.learn(ga.ops()).unwrap();
        for g in [&ga, &gb] {
            assert!(g.is_server(&s.id()) && !g.has(&s.id()) && g.envelope(&a, &s.id()).is_none());
        }
    }

    #[test]
    fn a_server_added_by_a_stolen_computer_goes_with_it() {
        let (a, m, s) = (Identity::new(), Identity::new(), Identity::new());
        let mut ga = Group::found(&a);
        let mut gm = admit(&mut ga, &a, &m);
        ga.remove(&a, m.id());
        hire(&mut gm, &m, &s);
        ga.learn(gm.ops()).unwrap();
        assert!(!ga.is_server(&s.id()));
    }

    #[test]
    fn strangers_cannot_fill_the_group_up() {
        let (a, s) = (Identity::new(), Identity::new());
        let mut g = Group::found(&a);
        hire(&mut g, &a, &s);
        let junk: Vec<Op> = (0..300)
            .map(|_| {
                let x = Identity::new();
                Op::new(&x, g.id, Act::Remove { id: x.id(), seen: vec![] })
            })
            .collect();
        let (n, key) = (g.ops().len(), g.key().unwrap().id);
        assert_eq!(g.learn(&junk), Ok(false));
        assert_eq!((g.ops().len(), g.key().unwrap().id), (n, key));
    }

    #[test]
    fn statements_read_as_before() {
        // A computer of 0.1.9 has the first three kinds: their bytes stay what they were.
        let a = Act::Remove { id: Id([1; 32]), seen: vec![] };
        assert_eq!(encode(&a)[0], 2);
        assert_eq!(encode(&Act::Serve { id: Id([1; 32]), box_id: Id([1; 32]), consent: vec![] })[0], 3);
    }
}
