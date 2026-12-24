//! A value that its copies share until one of them changes. A document is there several
//! times over: as the file has it, as it is now, and as it is being saved. A sheet of two
//! hundred thousand cells is held once for all of them.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Default)]
pub struct Shared<T>(Arc<T>);

impl<T> Shared<T> {
    /// Whether both are one and the same in memory.
    pub fn same(a: &Shared<T>, b: &Shared<T>) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }

    /// Where it is in memory, for as long as it lives.
    pub fn place(a: &Shared<T>) -> usize {
        Arc::as_ptr(&a.0) as usize
    }
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared(self.0.clone())
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

/// The first change of one that is shared makes a copy of its own.
impl<T: Clone> DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Shared::same(self, other) || *self.0 == *other.0
    }
}

impl<T> From<T> for Shared<T> {
    fn from(v: T) -> Self {
        Shared(Arc::new(v))
    }
}

impl<A, T: FromIterator<A>> FromIterator<A> for Shared<T> {
    fn from_iter<I: IntoIterator<Item = A>>(iter: I) -> Self {
        Shared::from(T::from_iter(iter))
    }
}

impl<T: IntoIterator + Clone> IntoIterator for Shared<T> {
    type Item = T::Item;
    type IntoIter = T::IntoIter;
    fn into_iter(self) -> T::IntoIter {
        Arc::try_unwrap(self.0).unwrap_or_else(|a| (*a).clone()).into_iter()
    }
}

impl<'a, T> IntoIterator for &'a Shared<T>
where
    &'a T: IntoIterator,
{
    type Item = <&'a T as IntoIterator>::Item;
    type IntoIter = <&'a T as IntoIterator>::IntoIter;
    fn into_iter(self) -> Self::IntoIter {
        (&*self.0).into_iter()
    }
}

impl<T: Serialize> Serialize for Shared<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(s)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Shared<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        T::deserialize(d).map(Shared::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn a_copy_is_made_by_the_first_change() {
        let a: Shared<BTreeMap<u32, u32>> = [(1, 2), (3, 4)].into_iter().collect();
        let mut b = a.clone();
        assert!(Shared::same(&a, &b) && a == b);
        assert_eq!(b.get(&1), Some(&2));
        assert!(Shared::same(&a, &b));
        b.insert(1, 5);
        assert!(!Shared::same(&a, &b) && a != b);
        assert_eq!((a[&1], b[&1], (&b).into_iter().count(), b.into_iter().count()), (2, 5, 2, 2));
        let text = serde_json::to_string(&a).unwrap();
        assert_eq!((text.as_str(), serde_json::from_str::<Shared<BTreeMap<u32, u32>>>(&text).unwrap() == a), (r#"{"1":2,"3":4}"#, true));
    }
}
