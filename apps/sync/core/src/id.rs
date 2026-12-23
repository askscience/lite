//! Names of computers, groups and keys: bytes on the wire, hex in the files and
//! messages people may look at.

use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};

macro_rules! name {
    ($(#[$doc:meta])* $n:ident, $len:literal) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $n(pub [u8; $len]);

        impl std::fmt::Display for $n {
            fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
            }
        }

        impl std::fmt::Debug for $n {
            fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                self.0[..4].iter().try_for_each(|b| write!(f, "{b:02x}"))
            }
        }

        impl std::str::FromStr for $n {
            type Err = ();
            fn from_str(s: &str) -> Result<Self, ()> {
                if s.len() != $len * 2 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(());
                }
                let mut b = [0; $len];
                for (i, b) in b.iter_mut().enumerate() {
                    *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| ())?;
                }
                Ok($n(b))
            }
        }

        impl Serialize for $n {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                if s.is_human_readable() { s.collect_str(self) } else { self.0.serialize(s) }
            }
        }

        impl<'de> Deserialize<'de> for $n {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                if d.is_human_readable() {
                    String::deserialize(d)?.parse().map_err(|_| D::Error::custom("not a name"))
                } else {
                    <[u8; $len]>::deserialize(d).map($n)
                }
            }
        }
    };
}

name!(
    /// A computer: its public key.
    Id, 32
);
name!(
    /// A group, one of its keys, or a document's place.
    Short, 16
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_hex_in_text() {
        let id = Id([0xab; 32]);
        assert_eq!(id.to_string().parse(), Ok(id));
        assert_eq!(serde_json::from_str::<Id>(&serde_json::to_string(&id).unwrap()).unwrap(), id);
        for bad in ["", "zz", "é", &"+1".repeat(32), &"é".repeat(32)] {
            assert!(bad.parse::<Id>().is_err(), "{bad}");
        }
    }
}
