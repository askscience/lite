//! The logins of the vault for the person's other computers, while lite-sync shares them.
//!
//! The vault is sealed with the login password of this computer, so its rows are of no
//! use on another one, and lite-sync cannot read them. While the vault is unlocked here,
//! each login is sealed a second time with a key that only the vaults of the group have
//! (a *shared key*), into the table lite-sync carries; and what came for this vault is
//! taken out, and sealed for it. While it is locked nothing of that happens: it waits.
//!
//! - Every vault has a key pair. The secret half is sealed under the vault's data key, the
//!   public one is in the table (`pub`).
//! - A shared key is sealed for each of those public keys (`wrap`). The first vault makes
//!   one; a vault that sees one it cannot open waits until another has sealed it for it.
//! - A row (`login`) is `<shared key's id>.<sealed>`, under a random name: neither the site
//!   nor the user name is in the clear.
//! - What each login was when it was last the same on both sides (`base`, a keyed hash)
//!   tells who changed it. When both did, the later change counts and the other one goes
//!   to `lost`, from where lite-sync offers it for undo.
//!
//! All of it is one transaction on a connection of its own.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_sync_core::browser::{all, get, put, whole, BASE, LOGIN, LOST, META, PUB, VAULT, WRAP};
use lite_sync_core::crypto::{hash, hex, open as open_with, random, seal as seal_with, seal_to, unhex, Identity};
use lite_sync_core::doc::LONG_MAX;
use lite_sync_core::id::Id;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::host::PluginCtx;
use crate::vault::{self, Key, Secret};

type Res<T> = Result<T, AppError>;

/// What [`fold`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Folded {
    /// Logins here are new, changed or gone.
    pub here: bool,
    /// There is something for lite-sync to carry.
    pub there: bool,
}

/// A login in a row of the table.
#[derive(Clone, Serialize, Deserialize)]
struct Shared {
    #[serde(flatten)]
    login: Secret,
    /// When it was changed (`YYYY-MM-DD HH:MM:SS`, UTC).
    at: String,
}

/// The vault was thrown away: its key pair and what it knew of the shared logins go. The
/// other computers keep theirs.
pub fn forget(db: &Db) -> Res<()> {
    // (The table is missing when nothing was ever shared.)
    let _ = db.execute("DELETE FROM browser_sync WHERE item IN (?1, ?2)", &[Value::text(VAULT), Value::text(BASE)]);
    Ok(())
}

/// The history was cleared here, up to now.
pub fn history_cleared(db: &Db) -> Res<()> {
    let now = db.query("SELECT datetime('now')", &[])?;
    match now.into_iter().next().and_then(|r| r.into_iter().next()) {
        Some(Value::Text(t)) => put(db, META, "cleared", Some(&t)),
        _ => Ok(()),
    }
}

/// Whether logins are shared from this computer.
pub fn is_on(ctx: &PluginCtx) -> bool {
    get(ctx.db(), META, "me").is_ok_and(|m| m.is_some())
}

/// Brings the vault and the shared logins together. Does nothing while the vault is
/// locked or logins are not shared.
pub fn fold(ctx: &PluginCtx, user: &str) -> Res<Folded> {
    let Some(key) = vault::peek_key(user) else { return Ok(Folded::default()) };
    if !is_on(ctx) {
        return Ok(Folded::default());
    }
    let db = ctx.another()?;
    whole(&db, || Fold { db: &db, user, key: &key, done: Folded::default() }.run())
}

struct Fold<'a> {
    db: &'a Db,
    user: &'a str,
    key: &'a Key,
    done: Folded,
}

/// `(shared key's id, the key)`, the newest last.
type Keys = BTreeMap<String, Zeroizing<[u8; 32]>>;

fn secret_of(b: &[u8]) -> Option<Zeroizing<[u8; 32]>> {
    Some(Zeroizing::new(b.try_into().ok()?))
}

fn open_row(keys: &Keys, name: &str, row: &str) -> Option<Shared> {
    let (k, sealed) = row.split_once('.')?;
    let b = unhex(sealed).filter(|b| b.len() > 24)?;
    let plain = open_with(keys.get(k)?, b[..24].try_into().ok()?, name.as_bytes(), &b[24..]).ok()?;
    let mut s: Shared = serde_json::from_slice(&plain).ok()?;
    // As `save` writes them, whoever wrote this one.
    let origin = vault::origin_of(&s.login.origin).filter(|_| !s.login.password.is_empty() && s.at.len() == 19)?;
    s.login.origin = origin;
    Some(s)
}

fn seal_row(keys: &Keys, name: &str, s: &Shared) -> Option<String> {
    let (id, key) = keys.last_key_value()?;
    let plain = Zeroizing::new(serde_json::to_vec(s).ok()?);
    let (nonce, ct) = seal_with(key, name.as_bytes(), &plain);
    let row = format!("{id}.{}{}", hex(&nonce), hex(&ct));
    (row.len() <= LONG_MAX).then_some(row)
}

impl Fold<'_> {
    /// Writes a row that travels.
    fn tell(&mut self, item: &str, key: &str, value: Option<&str>) -> Res<()> {
        self.done.there = true;
        put(self.db, item, key, value)
    }

    fn sealed(&self, name: &str) -> Res<Option<Zeroizing<Vec<u8>>>> {
        Ok(get(self.db, VAULT, name)?.and_then(|s| vault::open(self.key, &s, &format!("browser-sync:v1:{name}"))))
    }

    fn keep(&self, name: &str, secret: &[u8]) -> Res<()> {
        let sealed = vault::seal(self.key, secret, &format!("browser-sync:v1:{name}"))?;
        put(self.db, VAULT, name, Some(&sealed))
    }

    /// The vault's key pair, made when there is none or it is of a vault before this one.
    fn pair(&mut self, me: &str) -> Res<Identity> {
        if let Some(seed) = self.sealed("sec")?.and_then(|s| secret_of(&s)) {
            return Ok(Identity::from_seed(&seed));
        }
        let who = Identity::new();
        self.keep("sec", &*who.seed())?;
        // What was sealed for the one before opens no more: the others do it anew.
        for k in all(self.db, WRAP)?.keys().filter(|k| k.ends_with(&format!(".{me}"))) {
            self.tell(WRAP, k, None)?;
        }
        Ok(who)
    }

    /// The shared keys this vault can open; for each the other vaults get their copy.
    fn keys(&mut self, me: &str) -> Res<Keys> {
        let who = self.pair(me)?;
        let mine = who.box_id().to_string();
        if get(self.db, PUB, me)?.as_deref() != Some(&mine) {
            self.tell(PUB, me, Some(&mine))?;
        }
        let (pubs, wraps) = (all(self.db, PUB)?, all(self.db, WRAP)?);
        let mut keys = Keys::new();
        for name in all(self.db, VAULT)?.keys().filter_map(|k| k.strip_prefix("key.")) {
            if let Some(k) = self.sealed(&format!("key.{name}"))?.and_then(|s| secret_of(&s)) {
                keys.insert(name.to_string(), k);
            }
        }
        for (k, v) in &wraps {
            let Some((name, _)) = k.split_once('.').filter(|(name, id)| *id == me && !keys.contains_key(*name)) else { continue };
            if let Some(secret) = unhex(v).and_then(|b| who.unseal(&b).ok()).and_then(|s| secret_of(&s)) {
                self.keep(&format!("key.{name}"), &*secret)?;
                keys.insert(name.to_string(), secret);
            }
        }
        if keys.is_empty() {
            let of_another = |k: &String| k.split_once('.').is_some_and(|(_, id)| id != me && pubs.get(id).is_some_and(|p| !p.starts_with("paper:")));
            if wraps.keys().any(of_another) {
                return Ok(keys);
            }
            let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
            let name = format!("{:012x}{}", ms & 0xffff_ffff_ffff, hex(&random::<8>()));
            let secret = Zeroizing::new(random::<32>());
            self.keep(&format!("key.{name}"), &*secret)?;
            keys.insert(name, secret);
        }
        for (name, secret) in &keys {
            for (id, p) in &pubs {
                let to = p.strip_prefix("paper:").unwrap_or(p).parse::<Id>();
                if let (Ok(to), false) = (to, wraps.contains_key(&format!("{name}.{id}"))) {
                    let v = hex(&seal_to(&to, &**secret));
                    self.tell(WRAP, &format!("{name}.{id}"), Some(&v))?;
                }
            }
        }
        Ok(keys)
    }

    /// Tells one state of a login from another, to who has the vault's key only.
    fn print(&self, s: &Secret) -> String {
        let h = hash("a login as it was", &[self.key.as_slice(), s.origin.as_bytes(), s.username.as_bytes(), s.password.as_bytes(), s.note.as_bytes()]);
        hex(&h[..16])
    }

    fn lose(&mut self, keys: &Keys, name: &str, s: &Shared) -> Res<()> {
        match seal_row(keys, name, s) {
            Some(v) => self.tell(LOST, name, Some(&v)),
            None => Ok(()),
        }
    }

    fn send(&mut self, keys: &Keys, name: &str, id: &str, s: &Shared) -> Res<()> {
        let Some(v) = seal_row(keys, name, s) else {
            // A note as long as a book: it stays here.
            return Ok(());
        };
        self.tell(LOGIN, name, Some(&v))?;
        self.settle(name, id, &s.login)
    }

    fn take(&mut self, name: &str, id: &str, s: &Shared) -> Res<()> {
        vault::put_entry(self.db, self.user, self.key, id, &s.login, &s.at)?;
        self.done.here = true;
        self.settle(name, id, &s.login)
    }

    fn settle(&self, name: &str, id: &str, s: &Secret) -> Res<()> {
        put(self.db, BASE, name, Some(&format!("{id} {}", self.print(s))))
    }

    /// Both changed it, or both have it from before: the later one counts everywhere.
    fn decide(&mut self, keys: &Keys, name: &str, id: &str, here: &Shared, there: &Shared) -> Res<()> {
        if here.login == there.login {
            return self.settle(name, id, &here.login);
        }
        let (wins, loses) = if here.at > there.at { (here, there) } else { (there, here) };
        if loses.login.password != wins.login.password {
            self.lose(keys, name, loses)?;
        }
        if here.at > there.at {
            self.send(keys, name, id, here)
        } else {
            self.take(name, id, there)
        }
    }

    fn run(mut self) -> Res<Folded> {
        let Some(me) = get(self.db, META, "me")? else { return Ok(self.done) };
        let keys = self.keys(&me)?;
        if keys.is_empty() {
            return Ok(self.done);
        }
        let rows = all(self.db, LOGIN)?;
        let mut there: BTreeMap<String, Shared> = rows.iter().filter_map(|(k, v)| Some((k.clone(), open_row(&keys, k, v)?))).collect();
        let here: HashMap<String, Shared> = vault::load_from(self.db, self.user, self.key)?.into_iter().map(|(e, login)| (e.id, Shared { login, at: e.updated_at })).collect();
        let mut base: BTreeMap<String, (String, String)> = all(self.db, BASE)?.into_iter().filter_map(|(k, v)| v.split_once(' ').map(|(id, p)| (k, (id.to_string(), p.to_string())))).collect();
        self.one_of_each(&keys, &mut there, &mut base)?;

        let mut paired = BTreeSet::new();
        for (name, (id, was)) in &base {
            if !there.contains_key(name) && rows.contains_key(name) {
                // Sealed with a key this vault has not got yet.
                paired.insert(id.clone());
                continue;
            }
            match (here.get(id), there.get(name)) {
                (None, None) => put(self.db, BASE, name, None)?,
                (Some(h), None) if self.print(&h.login) == *was => {
                    vault::drop_entry(self.db, id)?;
                    put(self.db, BASE, name, None)?;
                    self.done.here = true;
                }
                // Deleted there and changed here since: it is still wanted.
                (Some(h), None) => self.send(&keys, name, id, h)?,
                (None, Some(t)) if self.print(&t.login) == *was => {
                    self.tell(LOGIN, name, None)?;
                    put(self.db, BASE, name, None)?;
                }
                (None, Some(t)) => self.take(name, id, t)?,
                (Some(h), Some(t)) => match (self.print(&h.login) == *was, self.print(&t.login) == *was) {
                    (true, true) => {}
                    (true, false) => self.take(name, id, t)?,
                    (false, true) => self.send(&keys, name, id, h)?,
                    (false, false) => self.decide(&keys, name, id, h, t)?,
                },
            }
            paired.insert(id.clone());
        }
        // Those that never met.
        let mut free: HashMap<(String, String), String> = there.iter().filter(|(k, _)| !base.contains_key(*k)).map(|(k, s)| ((s.login.origin.clone(), s.login.username.clone()), k.clone())).collect();
        for (id, h) in here.iter().filter(|(id, _)| !paired.contains(*id)) {
            match free.remove(&(h.login.origin.clone(), h.login.username.clone())) {
                Some(name) => self.decide(&keys, &name, id, h, &there[&name])?,
                None => self.send(&keys, &hex(&random::<16>()), id, h)?,
            }
        }
        for name in free.into_values() {
            self.take(&name, &uuid::Uuid::new_v4().to_string(), &there[&name])?;
        }
        Ok(self.done)
    }

    /// Two computers saved the same login before they met: one row stays, the same one on
    /// both, with the later password.
    fn one_of_each(&mut self, keys: &Keys, there: &mut BTreeMap<String, Shared>, base: &mut BTreeMap<String, (String, String)>) -> Res<()> {
        let mut first: HashMap<(String, String), String> = HashMap::new();
        for name in there.keys().cloned().collect::<Vec<_>>() {
            let slot = (there[&name].login.origin.clone(), there[&name].login.username.clone());
            let Some(stays) = first.get(&slot).cloned() else {
                first.insert(slot, name);
                continue;
            };
            let (a, b) = (there[&stays].clone(), there[&name].clone());
            let (wins, loses) = if b.at > a.at { (b, a) } else { (a, b) };
            if wins.login.password != loses.login.password {
                self.lose(keys, &stays, &loses)?;
            }
            if wins.login != there[&stays].login {
                if let Some(v) = seal_row(keys, &stays, &wins) {
                    self.tell(LOGIN, &stays, Some(&v))?;
                }
                there.insert(stays.clone(), wins);
            }
            there.remove(&name);
            self.tell(LOGIN, &name, None)?;
            if let Some(b) = base.remove(&name) {
                put(self.db, BASE, &name, None)?;
                if !base.contains_key(&stays) {
                    put(self.db, BASE, &stays, Some(&format!("{} {}", b.0, b.1)))?;
                    base.insert(stays, b);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lite_sync_core::browser::share_logins;

    use super::*;
    use crate::vault::{SaveRequest, KEY_LEN_FOR_TESTS};

    struct Pc {
        ctx: Arc<PluginCtx>,
        user: String,
        id: Id,
        _dir: tempfile::TempDir,
    }

    fn pc(n: u8) -> Pc {
        let dir = tempfile::tempdir().unwrap();
        let ctx = PluginCtx::open(&dir.path().join("browser.db"));
        ctx.ensure_schema();
        let p = Pc { ctx, user: format!("share-test-{}-{n}", hex(&random::<8>())), id: Id([n; 32]), _dir: dir };
        share_logins(p.ctx.db(), Some(&p.id)).unwrap();
        p.unlock();
        p
    }

    impl Pc {
        fn unlock(&self) {
            vault::keep_open(&self.user, Zeroizing::new([self.id.0[0]; KEY_LEN_FOR_TESTS]));
        }
        fn save(&self, site: &str, user: &str, pw: &str, at: &str) {
            let e = vault::save(&self.ctx, &self.user, &SaveRequest { id: None, site: site.into(), username: user.into(), password: pw.into(), note: String::new() }).unwrap();
            self.ctx.db().execute("UPDATE browser_passwords SET updated_at = ?1 WHERE id = ?2", &[Value::text(format!("2030-01-01 00:00:{at}")), Value::text(e.id)]).unwrap();
        }
        fn has(&self) -> Vec<(String, String, String)> {
            let mut v: Vec<_> = vault::list(&self.ctx, &self.user, None)
                .unwrap()
                .into_iter()
                .map(|e| {
                    let (u, p) = vault::reveal(&self.ctx, &self.user, &e.id).unwrap();
                    (e.origin.trim_start_matches("https://").to_string(), u, p.to_string())
                })
                .collect();
            v.sort();
            v
        }
        fn remove(&self, site: &str) {
            let e = vault::list(&self.ctx, &self.user, Some(site)).unwrap().remove(0);
            assert!(vault::remove(&self.ctx, &self.user, &e.id).unwrap());
        }
        fn fold(&self) -> Folded {
            fold(&self.ctx, &self.user).unwrap()
        }
        fn rows(&self, item: &str) -> BTreeMap<String, String> {
            all(self.ctx.db(), item).unwrap()
        }
    }

    /// What lite-sync does: the rows of `a` that changed since the last time go to `b`.
    fn carry(a: &Pc, b: &Pc, last: &mut BTreeMap<(String, String), String>) {
        let now: BTreeMap<(String, String), String> = [PUB, WRAP, LOGIN].iter().flat_map(|i| a.rows(i).into_iter().map(|(k, v)| ((i.to_string(), k), v))).collect();
        for (at, v) in &now {
            if last.get(at) != Some(v) {
                put(b.ctx.db(), &at.0, &at.1, Some(v)).unwrap();
            }
        }
        for at in last.keys().filter(|k| !now.contains_key(*k)) {
            put(b.ctx.db(), &at.0, &at.1, None).unwrap();
        }
        *last = [PUB, WRAP, LOGIN].iter().flat_map(|i| b.rows(i).into_iter().map(|(k, v)| ((i.to_string(), k), v))).collect();
    }

    /// Back and forth until both had their say.
    fn meet(a: &Pc, b: &Pc, last: &mut BTreeMap<(String, String), String>) {
        for _ in 0..3 {
            a.fold();
            carry(a, b, last);
            b.fold();
            carry(b, a, last);
        }
        assert_eq!((a.fold(), b.fold()), (Folded::default(), Folded::default()), "they agree, and are quiet");
    }

    fn entry(site: &str, user: &str, pw: &str) -> (String, String, String) {
        (site.into(), user.into(), pw.into())
    }

    #[test]
    fn logins_follow_each_other_one_by_one() {
        let (a, b, mut last) = (pc(1), pc(2), BTreeMap::new());
        a.save("https://one.example", "me", "a1", "01");
        b.save("https://two.example", "me", "b1", "02");
        meet(&a, &b, &mut last);
        assert_eq!(a.has(), [entry("one.example", "me", "a1"), entry("two.example", "me", "b1")]);
        assert_eq!(a.has(), b.has());
        // A change and a deletion travel, and a new one with the same site stays its own.
        a.save("https://one.example", "me", "a2", "10");
        b.remove("https://two.example");
        b.save("https://one.example", "other", "b9", "11");
        meet(&a, &b, &mut last);
        assert_eq!(a.has(), [entry("one.example", "me", "a2"), entry("one.example", "other", "b9")]);
        assert_eq!(a.has(), b.has());
        assert!(a.rows(LOST).is_empty() && b.rows(LOST).is_empty());
    }

    #[test]
    fn of_two_changes_the_later_counts_and_the_other_can_be_had_back() {
        let (a, b, mut last) = (pc(3), pc(4), BTreeMap::new());
        // Saved on both before they ever met.
        a.save("https://one.example", "me", "first", "01");
        b.save("https://one.example", "me", "second", "02");
        meet(&a, &b, &mut last);
        assert_eq!(a.has(), [entry("one.example", "me", "second")]);
        assert_eq!(b.has(), a.has());
        assert_eq!(a.rows(LOGIN).len(), 1);
        let lost = |p: &Pc| -> Vec<(String, String)> {
            let v = p.rows(LOST).into_iter().collect();
            put(p.ctx.db(), LOST, "", None).unwrap();
            p.ctx.db().execute("DELETE FROM browser_sync WHERE item = 'lost'", &[]).unwrap();
            v
        };
        let l = [lost(&a), lost(&b)].concat();
        assert_eq!(l.len(), 1);
        // Both change it while they are apart.
        a.save("https://one.example", "me", "from-a", "11");
        b.save("https://one.example", "me", "from-b", "10");
        meet(&a, &b, &mut last);
        assert_eq!(b.has(), [entry("one.example", "me", "from-a")]);
        assert_eq!(a.has(), b.has());
        let l = [lost(&a), lost(&b)].concat();
        // lite-sync brings it back: the row is what it was.
        put(a.ctx.db(), LOGIN, &l[0].0, Some(&l[0].1)).unwrap();
        meet(&a, &b, &mut last);
        assert_eq!(b.has(), [entry("one.example", "me", "from-b")]);
        // Deleted here and changed there: it is still wanted.
        a.remove("https://one.example");
        b.save("https://one.example", "me", "newest", "20");
        meet(&a, &b, &mut last);
        assert_eq!(a.has(), [entry("one.example", "me", "newest")]);
    }

    #[test]
    fn a_locked_vault_waits_and_nothing_is_readable_meanwhile() {
        let (a, b, mut last) = (pc(5), pc(6), BTreeMap::new());
        vault::lock(&b.user);
        a.save("https://bank.example", "somebody", "hunter2", "01");
        a.fold();
        carry(&a, &b, &mut last);
        assert_eq!(b.fold(), Folded::default());
        assert!(!b.rows(PUB).contains_key(&b.id.to_string()), "a locked vault says nothing");
        let raw = format!("{:?}{:?}{:?}{:?}", b.rows(LOGIN), b.rows(WRAP), b.rows(PUB), a.rows(VAULT));
        for word in ["bank", "somebody", "hunter2", &hex(b"hunter2"), &hex(b"bank")] {
            assert!(!raw.contains(word), "{word}");
        }
        // Unlocked, it says who it is; the other one seals the key for it; then it reads.
        b.unlock();
        assert!(b.fold().there && b.has().is_empty());
        carry(&b, &a, &mut last);
        assert!(a.fold().there);
        carry(&a, &b, &mut last);
        assert!(b.fold().here);
        assert_eq!(b.has(), [entry("bank.example", "somebody", "hunter2")]);
        assert_eq!(b.rows(VAULT).values().filter(|v| v.contains("hunter2")).count(), 0);
    }

    #[test]
    fn a_vault_thrown_away_deletes_nothing_elsewhere_and_gets_its_logins_back() {
        let (a, b, mut last) = (pc(7), pc(8), BTreeMap::new());
        a.save("https://one.example", "me", "pw", "01");
        meet(&a, &b, &mut last);
        vault::reset(&b.ctx, &b.user).unwrap();
        // Another password, another data key.
        vault::keep_open(&b.user, Zeroizing::new([99; KEY_LEN_FOR_TESTS]));
        meet(&a, &b, &mut last);
        assert_eq!(a.has(), [entry("one.example", "me", "pw")]);
        assert_eq!(b.has(), a.has());
    }

    #[test]
    fn a_row_moved_to_another_name_or_made_up_does_not_open() {
        let (a, b, mut last) = (pc(9), pc(10), BTreeMap::new());
        a.save("https://one.example", "me", "pw", "01");
        meet(&a, &b, &mut last);
        let (name, row) = b.rows(LOGIN).pop_first().unwrap();
        put(b.ctx.db(), LOGIN, &"0".repeat(32), Some(&row)).unwrap();
        put(b.ctx.db(), LOGIN, &"1".repeat(32), Some(&format!("{}.00ff", row.split_once('.').unwrap().0))).unwrap();
        assert!(!b.fold().here);
        assert_eq!(b.has().len(), 1);
        assert!(b.rows(LOGIN).contains_key(&name));
    }

    #[test]
    fn off_it_does_nothing() {
        let a = pc(11);
        share_logins(a.ctx.db(), None).unwrap();
        a.save("https://one.example", "me", "pw", "01");
        assert_eq!(a.fold(), Folded::default());
        assert!(a.rows(LOGIN).is_empty() && a.rows(PUB).is_empty());
    }
}
