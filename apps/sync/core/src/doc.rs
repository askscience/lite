//! Documents: a named set of values, each with the stamp of its last change. Merging
//! keeps the later value of every key, so two computers that changed different keys both
//! keep their change, and any order of merging ends the same.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clock::{Clock, Stamp};
use crate::crypto::{encode, hash, Refused};
use crate::id::Id;

/// A setting's value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Val {
    Flag(bool),
    Num(f64),
    Text(String),
}

pub const TEXT_MAX: usize = 4096;
/// The most a value takes at all: a sealed login with a long note.
pub const LONG_MAX: usize = 32 * 1024;
const KEY_MAX: usize = 120;
/// The most keys of one document.
pub const KEYS_MAX: usize = 1000;

impl Val {
    pub fn text(s: &str) -> Val {
        Val::Text(s.to_string())
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Val::Text(s) => Some(s),
            _ => None,
        }
    }

    /// A plain JSON value; lists and objects are none of ours.
    pub fn from_json(v: &Value) -> Option<Val> {
        match v {
            Value::Bool(b) => Some(Val::Flag(*b)),
            Value::Number(n) => n.as_f64().filter(|n| n.is_finite()).map(Val::Num),
            Value::String(s) if s.len() <= TEXT_MAX => Some(Val::Text(s.clone())),
            _ => None,
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Val::Flag(b) => Value::Bool(*b),
            Val::Num(n) if n.fract() == 0.0 && n.abs() < 1e15 => Value::from(*n as i64),
            Val::Num(n) => Value::from(*n),
            Val::Text(s) => Value::from(s.as_str()),
        }
    }

    fn sound(&self) -> bool {
        match self {
            Val::Flag(_) => true,
            Val::Num(n) => n.is_finite(),
            Val::Text(s) => s.len() <= LONG_MAX && !s.contains(['\n', '\r', '\0']),
        }
    }
}

/// `None`: the key was taken away, which is a change like another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub val: Option<Val>,
    pub stamp: Stamp,
}

/// Which document: the kind of thing, and its name when there are many.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DocId {
    pub item: String,
    pub name: String,
}

impl DocId {
    pub fn new(item: &str, name: &str) -> DocId {
        DocId { item: item.into(), name: name.into() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Doc {
    pub records: BTreeMap<String, Record>,
}

/// A value that gave way to a later one from another computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub key: String,
    /// What was here; the outer `None` when the key was never seen.
    pub old: Option<Option<Val>>,
    pub new: Option<Val>,
    pub by: Id,
}

impl Doc {
    pub fn get(&self, key: &str) -> Option<&Val> {
        self.records.get(key)?.val.as_ref()
    }

    pub fn set(&mut self, key: &str, val: Option<Val>, stamp: Stamp) {
        self.records.insert(key.to_string(), Record { val, stamp });
    }

    /// The same content gives the same digest.
    pub fn digest(&self) -> Id {
        Id(hash("content", &[&encode(self)]))
    }

    /// Everything that `other` may hold, or nothing of it.
    pub fn check(&self, now: u64) -> Result<(), Refused> {
        if self.records.len() > KEYS_MAX {
            return Err(Refused::Malformed);
        }
        for (k, r) in &self.records {
            if k.is_empty() || k.len() > KEY_MAX || k.contains(char::is_control) || !r.val.as_ref().is_none_or(Val::sound) {
                return Err(Refused::Malformed);
            }
            Clock::allows(now, &r.stamp)?;
        }
        Ok(())
    }

    /// Takes the later records of `other`. `wanted` says which key and value this
    /// computer has a use for: a value it refuses stays out.
    pub fn merge(&mut self, other: &Doc, clock: &mut Clock, wanted: impl Fn(&str, Option<&Val>) -> bool) -> Vec<Change> {
        let mut out = Vec::new();
        for (key, r) in &other.records {
            clock.saw(&r.stamp);
            let mine = self.records.get(key);
            if mine.is_some_and(|m| m.stamp >= r.stamp) || !wanted(key, r.val.as_ref()) {
                continue;
            }
            let old = mine.map(|m| m.val.clone());
            if old.as_ref() != Some(&r.val) {
                out.push(Change { key: key.clone(), old, new: r.val.clone(), by: r.stamp.by });
            }
            self.records.insert(key.clone(), r.clone());
        }
        out
    }

    /// The later stamp of the whole document, without key `but`.
    pub fn latest(&self, but: &str) -> Option<Stamp> {
        self.records.iter().filter(|(k, _)| *k != but).map(|(_, r)| r.stamp).max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Id = Id([1; 32]);
    const B: Id = Id([2; 32]);
    const NOW: u64 = 1_800_000_000_000;

    fn all(_: &str, _: Option<&Val>) -> bool {
        true
    }

    #[test]
    fn different_keys_both_stay_and_the_same_key_keeps_the_later() {
        let (mut ca, mut cb) = (Clock::default(), Clock::default());
        let (mut a, mut b) = (Doc::default(), Doc::default());
        a.set("dock", Some(Val::Flag(false)), ca.tick(NOW, A));
        a.set("gap", Some(Val::Num(8.0)), ca.tick(NOW + 5, A));
        b.set("menu", Some(Val::text("single")), cb.tick(NOW + 1, B));
        b.set("gap", Some(Val::Num(2.0)), cb.tick(NOW + 9, B));
        let (a0, b0) = (a.clone(), b.clone());
        let lost = a.merge(&b0, &mut ca, all);
        b.merge(&a0, &mut cb, all);
        assert_eq!(a, b);
        assert_eq!(a.digest(), b.digest());
        assert_eq!(a.get("gap"), Some(&Val::Num(2.0)));
        assert!(lost.contains(&Change { key: "gap".into(), old: Some(Some(Val::Num(8.0))), new: Some(Val::Num(2.0)), by: B }));
        assert!(a.merge(&b, &mut ca, all).is_empty());
    }

    #[test]
    fn a_deletion_is_a_change_and_old_news_does_not_undo_it() {
        let mut c = Clock::default();
        let mut a = Doc::default();
        a.set("gap", Some(Val::Num(8.0)), c.tick(NOW, A));
        let old = a.clone();
        a.set("gap", None, c.tick(NOW + 1, A));
        assert!(a.merge(&old, &mut c, all).is_empty());
        assert_eq!(a.get("gap"), None);
        let mut b = old;
        assert_eq!(b.merge(&a, &mut c, all).len(), 1);
        assert_eq!(b, a);
    }

    #[test]
    fn odd_documents_are_refused() {
        let s = |at| Stamp { at, count: 0, by: A };
        let doc = |k: &str, v: Val, at| {
            let mut d = Doc::default();
            d.set(k, Some(v), s(at));
            d
        };
        assert!(doc("a", Val::Flag(true), NOW).check(NOW).is_ok());
        assert_eq!(doc("a", Val::Flag(true), u64::MAX).check(NOW), Err(Refused::Clock));
        for (k, v) in [("", Val::Flag(true)), ("a\nb", Val::Flag(true)), ("a", Val::Num(f64::NAN)), ("a", Val::text("x\ny=1")), ("a", Val::Text("x".repeat(LONG_MAX + 1)))] {
            assert_eq!(doc(k, v, NOW).check(NOW), Err(Refused::Malformed));
        }
        let mut many = Doc::default();
        (0..=KEYS_MAX).for_each(|i| many.set(&i.to_string(), None, s(1)));
        assert!(many.check(NOW).is_err());
    }

    #[test]
    fn numbers_come_back_as_they_were_written() {
        for t in ["12", "0.55", "true", "\"@accent/30%\""] {
            let v: Value = serde_json::from_str(t).unwrap();
            assert_eq!(serde_json::to_string(&Val::from_json(&v).unwrap().to_json()).unwrap(), t);
        }
        assert!(Val::from_json(&serde_json::json!({"a": 1})).is_none());
    }
}
