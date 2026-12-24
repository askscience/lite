//! Pairing: how two computers that never met make sure of each other.
//!
//! One shows a code, the other is given it. The code is 60 random bits, made anew each
//! time, good for three minutes and for one computer. Everything needed to meet comes
//! out of it (stretched with Argon2id, then one key per purpose):
//!
//! - the key of a passing iroh endpoint ([`Code::endpoint`]). Who has the code knows its
//!   public half, so the connection reaches the computer that shows the code or nobody:
//!   that is TLS with a known key, and needs no server that introduces the two;
//! - the key for proving to know the code ([`Code::proof`]), over the connection's own
//!   exported secret, so a proof is worth nothing elsewhere;
//! - the key of the calls for each other on the local network ([`Code::beacon`]).
//!
//! What a code cannot rule out is that somebody else saw it and was quicker. So both
//! then show six digits, made of both identities and of a number each drew, where one had
//! to commit to its own before seeing the other's (as Bluetooth's numeric comparison
//! does): somebody in the middle has one chance in a million to make them equal, and the
//! two persons, or the one with two computers, say yes on both.

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::config::clean_name;
use crate::crypto::{derive, encode, hash, random, verify, Identity, Refused};
use crate::group::Op;
use crate::id::{Id, Short};

/// How long a code is good, and how long the two may take to say yes, in seconds.
pub const CODE_LIVES: u64 = 180;
pub const ANSWER_LIVES: u64 = 120;
/// Wrong proofs before the code is thrown away.
pub const TRIES: u32 = 5;

/// Crockford's base 32: no I, L, O, U.
const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const LEN: usize = 12;

#[derive(Clone, PartialEq, Eq)]
pub struct Code(Zeroizing<String>);

/// The keys that come out of a code.
pub struct Keys {
    pub endpoint: Zeroizing<[u8; 32]>,
    pub beacon: Zeroizing<[u8; 32]>,
    proof: Zeroizing<[u8; 32]>,
}

impl Code {
    pub fn new() -> Code {
        let b = random::<LEN>();
        Code(Zeroizing::new(b.iter().map(|b| LETTERS[(b & 31) as usize] as char).collect()))
    }

    /// As typed: any case, spaces and dashes anywhere, O for 0 and I or L for 1.
    pub fn read(s: &str) -> Option<Code> {
        let mut out = String::new();
        for c in s.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            if !LETTERS.contains(&u8::try_from(c).ok()?) || out.len() == LEN {
                return None;
            }
            out.push(c);
        }
        (out.len() == LEN).then(|| Code(Zeroizing::new(out)))
    }

    /// In groups of four, to read aloud and type.
    pub fn shown(&self) -> String {
        [&self.0[..4], &self.0[4..8], &self.0[8..]].join("-")
    }

    /// Slow on purpose (about a tenth of a second, 19 MB).
    pub fn keys(&self) -> Keys {
        let params = argon2::Params::new(19 * 1024, 2, 1, Some(32)).expect("good numbers");
        let mut k = Zeroizing::new([0; 32]);
        // The code is random and used once: nobody can have a table for it.
        argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params).hash_password_into(self.0.as_bytes(), b"lite-sync pairing v1", &mut *k).expect("good lengths");
        Keys { endpoint: derive(&*k, "pairing endpoint"), beacon: derive(&*k, "pairing beacon"), proof: derive(&*k, "pairing proof") }
    }
}

impl Default for Code {
    fn default() -> Self {
        Code::new()
    }
}

/// The code with the ways to the computer that shows it: what the QR code holds and the
/// copy button copies.
#[derive(Clone, PartialEq, Eq)]
pub struct Link {
    pub code: Code,
    pub addrs: Vec<std::net::SocketAddr>,
    /// Of a server: where it is on the internet (`name:port` or `ip:port`), written with a
    /// `!` before it. Who enters such a link means to go there, whatever is chosen for the
    /// computers.
    pub public: Vec<String>,
}

const SCHEME: &str = "lite-sync:";
const ADDRS: usize = 8;
const PUBLIC: usize = 4;

impl Link {
    pub fn text(&self) -> String {
        let a: Vec<String> = self.addrs.iter().take(ADDRS).map(|a| a.to_string()).chain(self.public.iter().take(PUBLIC).map(|p| format!("!{p}"))).collect();
        format!("{SCHEME}{}{}{}", self.code.shown(), if a.is_empty() { "" } else { "?" }, a.join(","))
    }

    /// A link, or a code alone.
    pub fn read(s: &str) -> Option<Link> {
        let s = s.trim();
        let Some(rest) = s.get(..SCHEME.len()).filter(|p| p.eq_ignore_ascii_case(SCHEME)).map(|_| &s[SCHEME.len()..]) else {
            return Some(Link { code: Code::read(s)?, addrs: Vec::new(), public: Vec::new() });
        };
        let (code, addrs) = rest.split_once('?').unwrap_or((rest, ""));
        let named = |p: &&str| p.len() <= 260 && p.contains(':') && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.:[]".contains(&b));
        Some(Link {
            code: Code::read(code)?,
            addrs: addrs.split(',').filter_map(|a| a.parse().ok()).take(ADDRS).collect(),
            public: addrs.split(',').filter_map(|a| a.strip_prefix('!')).filter(named).take(PUBLIC).map(String::from).collect(),
        })
    }
}

/// Who a computer is, as it says when pairing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub id: Id,
    pub box_id: Id,
    pub name: String,
    /// Its group, and whether there are others in it.
    pub group: Short,
    pub others: bool,
}

/// What comes next, or first something the other has not heard about its own group
/// ([`crate::store::Store::news_for`]): it starts over from there, with a new card.
#[derive(Serialize, Deserialize)]
pub enum Say<T> {
    It(T),
    News(Vec<Op>),
    /// The answer of a server: it will keep the group's documents, not join the group.
    /// Only ever instead of [`Say::It`] with a [`Welcome`].
    Serve(T),
}

/// First message, from the computer that was given the code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Knock {
    card: Card,
    sig: Vec<u8>,
    mac: Vec<u8>,
}

impl Knock {
    pub fn card(&self) -> &Card {
        &self.card
    }
}

/// The answer of the one that shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    card: Card,
    commit: Id,
    sig: Vec<u8>,
    mac: Vec<u8>,
}

/// One side of a pairing under way: what both know, and what goes into the number.
pub struct Meeting {
    pub other: Card,
    knock: Knock,
    welcome: Welcome,
    bind: [u8; 32],
    /// The one that shows the code is a server.
    pub server: bool,
}

/// What a server signs and proves is under names of its own: its answer is never taken
/// for a computer's, nor the other way round.
fn side(server: bool) -> &'static str {
    if server { "welcome of a server" } else { "welcome" }
}

fn mac(keys: &Keys, side: &str, bind: &[u8; 32], body: &[u8]) -> Hmac<Sha256> {
    let mut m = Hmac::<Sha256>::new_from_slice(&*keys.proof).expect("any length");
    m.update(&hash(side, &[bind, body]));
    m
}

fn made_by(card: &Card, side: &str, bind: &[u8; 32], extra: &[u8], sig: &[u8]) -> Result<(), Refused> {
    verify(&card.id, side, &encode(&(bind, card, extra)), sig)
}

/// `bind` is the secret exported from the connection (RFC 9266's idea): both ends of one
/// TLS session have the same, nobody else does.
pub fn knock(keys: &Keys, who: &Identity, card: Card, bind: &[u8; 32]) -> Knock {
    let sig = who.sign("knock", &encode(&(bind, &card, &[] as &[u8])));
    let mac = mac(keys, "knock", bind, &encode(&(&card, &sig))).finalize().into_bytes().to_vec();
    Knock { card, sig, mac }
}

/// Is it from somebody with the code? The caller counts the wrong ones ([`TRIES`]), and
/// takes no second right one.
pub fn check_knock(keys: &Keys, k: &Knock, bind: &[u8; 32]) -> Result<(), Refused> {
    mac(keys, "knock", bind, &encode(&(&k.card, &k.sig))).verify_slice(&k.mac).map_err(|_| Refused::Stranger)?;
    made_by(&k.card, "knock", bind, &[], &k.sig)
}

fn commitment(bind: &[u8; 32], drawn: &Id) -> Id {
    Id(hash("commitment", &[bind, &drawn.0]))
}

/// The answer to a good knock. `drawn` is told only after the other's was ([`number`]).
pub fn welcome(keys: &Keys, who: &Identity, card: Card, k: Knock, bind: [u8; 32], drawn: &Id, server: bool) -> (Welcome, Meeting) {
    let commit = commitment(&bind, drawn);
    let sig = who.sign(side(server), &encode(&(&bind, &card, &commit.0[..])));
    let mac = mac(keys, side(server), &bind, &encode(&(&card, &commit, &sig))).finalize().into_bytes().to_vec();
    let w = Welcome { card, commit, sig, mac };
    (w.clone(), Meeting { other: tidy(&k.card), knock: k, welcome: w, bind, server })
}

pub fn check_welcome(keys: &Keys, k: Knock, w: Welcome, bind: [u8; 32], server: bool) -> Result<Meeting, Refused> {
    mac(keys, side(server), &bind, &encode(&(&w.card, &w.commit, &w.sig))).verify_slice(&w.mac).map_err(|_| Refused::Stranger)?;
    made_by(&w.card, side(server), &bind, &w.commit.0, &w.sig)?;
    if w.card.id == k.card.id {
        return Err(Refused::Stranger);
    }
    Ok(Meeting { other: tidy(&w.card), knock: k, welcome: w, bind, server })
}

fn tidy(c: &Card) -> Card {
    let name = clean_name(&c.name);
    Card { name: if name.is_empty() { "?".into() } else { name }, ..c.clone() }
}

/// Did the one that shows the code draw what it said it had?
pub fn check_drawn(m: &Meeting, theirs: &Id) -> Result<(), Refused> {
    if commitment(&m.bind, theirs) == m.welcome.commit { Ok(()) } else { Err(Refused::Signature) }
}

/// The six digits both show. `first` was drawn by the one that was given the code,
/// `second` by the one that shows it.
pub fn number(m: &Meeting, first: &Id, second: &Id) -> String {
    // Both saw the same kind of answer, or they show different digits.
    let h = hash(if m.server { "number with a server" } else { "number" }, &[&m.bind, &encode(&m.knock), &encode(&m.welcome), &first.0, &second.0]);
    let n = u64::from_le_bytes(h[..8].try_into().expect("eight")) % 1_000_000;
    format!("{n:06}")
}

/// Which of the two lets the other into its group: the one that shows the code, unless
/// it is alone and the other is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    Shows,
    Given,
}

/// `None` when both have others, in two groups.
pub fn host(shows: &Card, given: &Card) -> Option<Host> {
    match (shows.others, given.others) {
        _ if shows.group == given.group => Some(Host::Shows),
        (true, true) => None,
        (false, true) => Some(Host::Given),
        _ => Some(Host::Shows),
    }
}

impl Meeting {
    pub fn host(&self) -> Option<Host> {
        let (shows, given) = (&self.welcome.card, &self.knock.card);
        if self.server {
            // The computer takes the server on. One that serves another group stays there.
            return (!shows.others || shows.group == given.group).then_some(Host::Given);
        }
        host(shows, given)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(who: &Identity, name: &str) -> Card {
        Card { id: who.id(), box_id: who.box_id(), name: name.into(), group: Short(random()), others: false }
    }

    #[test]
    fn codes_as_people_type_them() {
        let c = Code::new();
        assert_eq!(c.shown().len(), 14);
        assert!(Code::read(&c.shown().to_lowercase().replace('-', " ")).unwrap() == c);
        assert!(Code::read("oOiI-lL00-1111").unwrap() == Code::read("001111001111").unwrap());
        for bad in ["", "1234", "0000-0000-000U", "0000-0000-00000", "0000-0000-000é"] {
            assert!(Code::read(bad).is_none(), "{bad}");
        }
        let l = Link { code: c.clone(), addrs: vec!["192.168.1.2:4000".parse().unwrap(), "[fd00::1]:4000".parse().unwrap()], public: vec!["sync.example.org:7685".into(), "[2001:db8::1]:2".into()] };
        assert!(Link::read(&l.text()).unwrap() == l);
        assert!(Link::read(&c.shown()).unwrap().addrs.is_empty());
        assert!(Link::read("LITE-SYNC:0000-0000-0000?x,y").unwrap().addrs.is_empty());
        assert!(Link::read("lite-sync:0000-0000-0000?!a b:1,!x,!é:1").unwrap().public.is_empty());
        assert!(Link::read("lite-sync:é").is_none() && Link::read("ééééééééé").is_none());
    }

    #[test]
    fn a_code_gives_the_same_keys_and_another_gives_others() {
        let c = Code::new();
        let (a, b, x) = (c.keys(), Code::read(&c.shown()).unwrap().keys(), Code::new().keys());
        assert_eq!((*a.endpoint, *a.proof, *a.beacon), (*b.endpoint, *b.proof, *b.beacon));
        assert_ne!(*a.endpoint, *x.endpoint);
        assert_ne!(*a.endpoint, *a.proof);
    }

    #[test]
    fn two_computers_meet() {
        let (r, j, keys, bind) = (Identity::new(), Identity::new(), Code::new().keys(), random());
        let k = knock(&keys, &j, card(&j, "Net\nbook"), &bind);
        check_knock(&keys, &k, &bind).unwrap();
        let (n1, n2) = (Id(random()), Id(random()));
        let (w, mr) = welcome(&keys, &r, card(&r, "Desk"), k.clone(), bind, &n2, false);
        let mj = check_welcome(&keys, k, w, bind, false).unwrap();
        check_drawn(&mj, &n2).unwrap();
        assert_eq!((mr.other.name.as_str(), mj.other.name.as_str()), ("Netbook", "Desk"));
        assert_eq!(number(&mr, &n1, &n2), number(&mj, &n1, &n2));
        // One that shows another number than it had said.
        assert!(check_drawn(&mj, &n1).is_err());
    }

    #[test]
    fn a_wrong_code_a_changed_word_or_another_connection_fail() {
        let (r, j, keys, bind) = (Identity::new(), Identity::new(), Code::new().keys(), random());
        let k = knock(&keys, &j, card(&j, "B"), &bind);
        assert!(check_knock(&Code::new().keys(), &k, &bind).is_err());
        // Repeated on another connection.
        assert!(check_knock(&keys, &k, &random()).is_err());
        let mut other = k.clone();
        other.card.id = r.id();
        assert!(check_knock(&keys, &other, &bind).is_err());
        // With the code, in the name of a computer whose key it has not.
        assert!(check_knock(&keys, &knock(&keys, &r, card(&j, "B"), &bind), &bind).is_err());
        let (mut w, _) = welcome(&keys, &r, card(&r, "A"), k.clone(), bind, &Id(random()), false);
        w.commit = Id(random());
        assert!(check_welcome(&keys, k, w, bind, false).is_err());
    }

    #[test]
    fn somebody_in_the_middle_with_the_code_shows_another_number() {
        // m saw the code: it answers j as if it were r, and knocks at r as if it were j.
        let (r, j, m, keys) = (Identity::new(), Identity::new(), Identity::new(), Code::new().keys());
        let (b1, b2) = (random(), random());
        let kj = knock(&keys, &j, card(&j, "B"), &b1);
        let km = knock(&keys, &m, card(&m, "B"), &b2);
        let (n1, n2, nm) = (Id(random()), Id(random()), Id(random()));
        let (_, mr) = welcome(&keys, &r, card(&r, "A"), km, b2, &n2, false);
        let (wm, _) = welcome(&keys, &m, card(&m, "A"), kj.clone(), b1, &nm, false);
        let mj = check_welcome(&keys, kj, wm, b1, false).unwrap();
        // (Equal once in a million: compare what the digits are made of.)
        assert_ne!(hash("n", &[&encode(&mr.knock), &encode(&mr.welcome)]), hash("n", &[&encode(&mj.knock), &encode(&mj.welcome)]));
        assert_eq!(number(&mr, &n1, &n2).len(), 6);
        assert_eq!(number(&mj, &n1, &nm).len(), 6);
    }

    #[test]
    fn who_has_others_takes_the_other_in() {
        let who = Identity::new();
        let (alone, mut many) = (card(&who, "a"), card(&who, "b"));
        many.others = true;
        let many2 = Card { group: Short(random()), ..many.clone() };
        assert_eq!(host(&alone, &many), Some(Host::Given));
        assert_eq!(host(&many, &alone), Some(Host::Shows));
        assert_eq!(host(&many, &many2), None);
        assert_eq!(host(&many, &many.clone()), Some(Host::Shows));
    }

    #[test]
    fn a_server_is_not_taken_for_a_computer() {
        let (s, j, keys, bind) = (Identity::new(), Identity::new(), Code::new().keys(), random());
        let k = knock(&keys, &j, card(&j, "Desk"), &bind);
        let (n1, n2) = (Id(random()), Id(random()));
        let (w, ms) = welcome(&keys, &s, card(&s, "Attic"), k.clone(), bind, &n2, true);
        assert!(check_welcome(&keys, k.clone(), w.clone(), bind, false).is_err(), "passed off as a computer's");
        let mj = check_welcome(&keys, k.clone(), w, bind, true).unwrap();
        assert_eq!(number(&ms, &n1, &n2), number(&mj, &n1, &n2));
        assert_eq!((ms.host(), mj.host()), (Some(Host::Given), Some(Host::Given)));
        // The digits are of the role too: the same words, thought to be of a computer.
        let mut other = mj;
        other.server = false;
        let made = |m: &Meeting| hash(if m.server { "number with a server" } else { "number" }, &[&m.bind]);
        assert_ne!(made(&ms), made(&other));
        // And a computer's answer is not a server's.
        let (w, _) = welcome(&keys, &s, card(&s, "Attic"), k.clone(), bind, &n2, false);
        assert!(check_welcome(&keys, k, w, bind, true).is_err());
    }

    #[test]
    fn a_server_keeps_to_one_group() {
        let (s, j, keys, bind) = (Identity::new(), Identity::new(), Code::new().keys(), random());
        let k = knock(&keys, &j, card(&j, "Desk"), &bind);
        let busy = Card { others: true, ..card(&s, "Attic") };
        let (_, m) = welcome(&keys, &s, busy.clone(), k.clone(), bind, &Id(random()), true);
        assert_eq!(m.host(), None);
        let same = Card { group: k.card().group, ..busy };
        let (_, m) = welcome(&keys, &s, same, k, bind, &Id(random()), true);
        assert_eq!(m.host(), Some(Host::Given));
    }
}
