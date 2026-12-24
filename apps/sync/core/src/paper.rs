//! The recovery code: a member of the group that is no computer but a line on paper.
//!
//! The code is 130 random bits; the identity made of them is let into the group like a
//! computer, so everything that holds for one holds for it: the others seal every new
//! key for it (the envelopes wait on the server), and removing it makes a new key. With
//! the code, and a server that has the documents, a new computer reads them all and lets
//! itself in. Nothing of the code is kept anywhere.

use zeroize::Zeroizing;

use crate::crypto::{derive, hash, random, Identity};

const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// 130 bits, and two letters that find a slip of the pen.
const LEN: usize = 26;
const ALL: usize = LEN + 2;

#[derive(Clone, PartialEq, Eq)]
pub struct Paper(Zeroizing<String>);

fn check(code: &str) -> String {
    let h = hash("recovery code", &[code.as_bytes()]);
    h[..ALL - LEN].iter().map(|b| LETTERS[(b & 31) as usize] as char).collect()
}

impl Paper {
    pub fn new() -> Paper {
        let code: String = random::<LEN>().iter().map(|b| LETTERS[(b & 31) as usize] as char).collect();
        let sum = check(&code);
        Paper(Zeroizing::new(code + &sum))
    }

    /// As typed; nothing when a letter is wrong.
    pub fn read(s: &str) -> Option<Paper> {
        let mut out = Zeroizing::new(String::new());
        for c in s.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            if !LETTERS.contains(&u8::try_from(c).ok()?) || out.len() == ALL {
                return None;
            }
            out.push(c);
        }
        (out.len() == ALL && check(&out[..LEN]) == out[LEN..]).then_some(Paper(out))
    }

    /// In groups of four, to write down.
    pub fn shown(&self) -> String {
        self.0.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join("-")
    }

    pub fn identity(&self) -> Identity {
        Identity::from_seed(&derive(self.0.as_bytes(), "recovery identity"))
    }
}

impl Default for Paper {
    fn default() -> Self {
        Paper::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_read_back_and_a_slip_is_found() {
        let p = Paper::new();
        assert_eq!(p.shown().len(), 34);
        let typed = p.shown().to_lowercase().replace('-', " ");
        assert_eq!(Paper::read(&typed).unwrap().identity().id(), p.identity().id());
        assert_ne!(Paper::new().identity().id(), p.identity().id());
        let mut missed = 0;
        for i in 0..LEN {
            let mut c: Vec<u8> = p.0.bytes().collect();
            c[i] = if c[i] == b'7' { b'8' } else { b'7' };
            missed += usize::from(Paper::read(&String::from_utf8(c).unwrap()).is_some());
        }
        // (One slip in a thousand is not found.)
        assert!(missed <= 1);
        for bad in ["", "ABCD", &"0".repeat(29), &"é".repeat(14)] {
            assert!(Paper::read(bad).is_none(), "{bad}");
        }
    }
}
