//! Keys and sealed things. Only standard parts, each used for what it is made for:
//!
//! - **Ed25519** ([`iroh_base::SecretKey`]): a computer's identity. The same key
//!   authenticates its iroh connections; what it signs here starts with a purpose of
//!   its own ([`Identity::sign`]), so no signature is good for anything else.
//! - **XChaCha20-Poly1305**: seals documents. Its 192-bit nonces are drawn at random,
//!   which is safe for any number of messages a desktop can write.
//! - **HKDF-SHA256**: one key per purpose out of one secret, by its `info`.
//! - **Sealed boxes** (`crypto_box`, libsodium's construction): the group's key for one
//!   computer, so that who only carries it learns nothing.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::id::{Id, Short};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Not signed by who it says, or changed on the way.
    Signature,
    /// Not sealed with that key, or changed on the way.
    Sealed,
    /// Made for another group.
    Group,
    /// From a computer that is not (or no longer) in the group.
    Stranger,
    /// Sealed with a key this computer does not have.
    NoKey,
    /// Seen before, or older than what was seen.
    Replayed,
    /// Larger than allowed, or not what it should be.
    Malformed,
    /// Stamped in the future: one of the two clocks is wrong.
    Clock,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Refused {}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    OsRng.fill_bytes(&mut b);
    b
}

pub fn hex(b: &[u8]) -> String {
    use std::fmt::Write;
    b.iter().fold(String::with_capacity(b.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// One key for `purpose` out of `secret`.
pub fn derive(secret: &[u8], purpose: &str) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0; 32]);
    Hkdf::<Sha256>::new(Some(b"lite-sync v1"), secret).expand(purpose.as_bytes(), &mut *out).expect("32 bytes are few enough");
    out
}

pub fn hash(purpose: &str, parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    // Lengths first: no two lists of parts give the same bytes.
    for p in std::iter::once(&purpose.as_bytes()).chain(parts) {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p);
    }
    h.finalize().into()
}

pub fn encode<T: Serialize>(v: &T) -> Vec<u8> {
    postcard::to_allocvec(v).expect("plain data")
}

/// The whole of `b` as a `T`; bytes left over are an error too.
pub fn decode<'a, T: Deserialize<'a>>(b: &'a [u8]) -> Result<T, Refused> {
    match postcard::take_from_bytes(b) {
        Ok((v, [])) => Ok(v),
        _ => Err(Refused::Malformed),
    }
}

/// A computer's own secret: 32 random bytes, everything else is derived.
pub struct Identity {
    key: iroh_base::SecretKey,
    boxed: crypto_box::SecretKey,
}

impl Identity {
    pub fn new() -> Identity {
        Identity::from_seed(&random())
    }

    pub fn from_seed(seed: &[u8; 32]) -> Identity {
        Identity { key: iroh_base::SecretKey::from_bytes(seed), boxed: crypto_box::SecretKey::from(*derive(seed, "box key")) }
    }

    /// The secret, to keep (0600) and for iroh's endpoint.
    pub fn seed(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.key.to_bytes())
    }

    pub fn id(&self) -> Id {
        Id(*self.key.public().as_bytes())
    }

    /// Where the group's key is sealed to.
    pub fn box_id(&self) -> Id {
        Id(*self.boxed.public_key().as_bytes())
    }

    pub fn sign(&self, purpose: &str, body: &[u8]) -> Vec<u8> {
        self.key.sign(&hash(purpose, &[body])).to_bytes().to_vec()
    }

    pub fn unseal(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, Refused> {
        self.boxed.unseal(sealed).map(Zeroizing::new).map_err(|_| Refused::Sealed)
    }
}

impl Default for Identity {
    fn default() -> Self {
        Identity::new()
    }
}

pub fn verify(by: &Id, purpose: &str, body: &[u8], sig: &[u8]) -> Result<(), Refused> {
    let key = iroh_base::PublicKey::from_bytes(&by.0).map_err(|_| Refused::Signature)?;
    let sig: [u8; 64] = sig.try_into().map_err(|_| Refused::Signature)?;
    key.verify(&hash(purpose, &[body]), &iroh_base::Signature::from_bytes(&sig)).map_err(|_| Refused::Signature)
}

/// `data` for the computer whose [`Identity::box_id`] is `to`.
pub fn seal_to(to: &Id, data: &[u8]) -> Vec<u8> {
    crypto_box::PublicKey::from(to.0).seal(&mut OsRng, data).expect("a short message")
}

/// Seals `data` with `key`; `clear` travels readable beside it and cannot be changed.
pub fn seal(key: &[u8; 32], clear: &[u8], data: &[u8]) -> ([u8; 24], Vec<u8>) {
    let nonce: [u8; 24] = random();
    let ct = XChaCha20Poly1305::new(key.into()).encrypt(XNonce::from_slice(&nonce), Payload { msg: data, aad: clear }).expect("a short message");
    (nonce, ct)
}

pub fn open(key: &[u8; 32], nonce: &[u8; 24], clear: &[u8], ct: &[u8]) -> Result<Zeroizing<Vec<u8>>, Refused> {
    XChaCha20Poly1305::new(key.into()).decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad: clear }).map(Zeroizing::new).map_err(|_| Refused::Sealed)
}

/// What anybody carrying a sealed document can read of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    pub v: u8,
    pub group: Short,
    /// Which of the group's keys sealed it.
    pub key: Short,
    pub author: Id,
    /// A random name for the document: the author's next copy replaces this one.
    pub slot: Short,
    /// Grows with every copy the author makes.
    pub copy: u64,
}

/// A document of one computer, sealed for the group and signed by its author. This is
/// all that a computer storing it for the others would hold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob {
    pub head: Head,
    nonce: [u8; 24],
    ct: Vec<u8>,
    sig: Vec<u8>,
}

/// The most a sealed document takes.
pub const BLOB_MAX: usize = 512 * 1024;
/// Documents are filled up to a multiple of this, so their size says little.
const PAD: usize = 1024;

impl Blob {
    pub fn seal(who: &Identity, key: &[u8; 32], head: Head, data: &[u8]) -> Blob {
        let mut padded = Zeroizing::new(Vec::with_capacity(data.len() + 4 + PAD));
        padded.extend_from_slice(&(data.len() as u32).to_le_bytes());
        padded.extend_from_slice(data);
        let full = padded.len().next_multiple_of(PAD);
        padded.resize(full, 0);
        let (nonce, ct) = seal(&derive(key, "documents"), &encode(&head), &padded);
        let mut b = Blob { head, nonce, ct, sig: Vec::new() };
        b.sig = who.sign("document", &b.signed());
        b
    }

    fn signed(&self) -> Vec<u8> {
        encode(&(&self.head, &self.nonce, &self.ct))
    }

    /// Signed by the author it names? (All that can be asked without the group's key.)
    pub fn check(&self) -> Result<(), Refused> {
        if self.head.v != 1 || self.ct.len() > BLOB_MAX {
            return Err(Refused::Malformed);
        }
        verify(&self.head.author, "document", &self.signed(), &self.sig)
    }

    pub fn open(&self, key: &[u8; 32]) -> Result<Zeroizing<Vec<u8>>, Refused> {
        self.check()?;
        let mut data = open(&derive(key, "documents"), &self.nonce, &encode(&self.head), &self.ct)?;
        let len = data.get(..4).map(|l| u32::from_le_bytes(l.try_into().expect("four")) as usize).ok_or(Refused::Malformed)?;
        if len > data.len() - 4 {
            return Err(Refused::Malformed);
        }
        data.truncate(len + 4);
        data.drain(..4);
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(who: &Identity) -> Head {
        Head { v: 1, group: Short(random()), key: Short(random()), author: who.id(), slot: Short(random()), copy: 1 }
    }

    #[test]
    fn who_carries_a_document_reads_nothing_of_it() {
        let (who, key) = (Identity::new(), random::<32>());
        let b = Blob::seal(&who, &key, head(&who), b"palette.accent=#ff9a5c");
        let bytes = encode(&b);
        for secret in [&b"accent"[..], b"ff9a5c", b"palette", &key] {
            assert!(!bytes.windows(secret.len()).any(|w| w == secret));
        }
        assert_eq!(*b.open(&key).unwrap(), b"palette.accent=#ff9a5c");
        // Two sizes, one length on the wire.
        assert_eq!(bytes.len(), encode(&Blob::seal(&who, &key, head(&who), &[7; 900])).len());
    }

    #[test]
    fn every_changed_byte_is_refused() {
        let (who, key) = (Identity::new(), random::<32>());
        let bytes = encode(&Blob::seal(&who, &key, head(&who), b"dock=1"));
        for i in 0..bytes.len() {
            let mut b = bytes.clone();
            b[i] ^= 1;
            assert!(decode::<Blob>(&b).and_then(|b| b.open(&key).map(|_| ())).is_err(), "byte {i}");
        }
    }

    #[test]
    fn a_key_holder_cannot_write_in_the_name_of_another() {
        let (a, b, key) = (Identity::new(), Identity::new(), random::<32>());
        // b knows the group's key and claims to be a.
        assert_eq!(Blob::seal(&b, &key, head(&a), b"x").open(&key), Err(Refused::Signature));
        assert_eq!(Blob::seal(&a, &key, head(&a), b"x").open(&random()), Err(Refused::Sealed));
    }

    #[test]
    fn a_signature_is_good_for_its_purpose_only() {
        let a = Identity::new();
        let s = a.sign("document", b"x");
        assert!(verify(&a.id(), "document", b"x", &s).is_ok());
        assert!(verify(&a.id(), "group", b"x", &s).is_err());
        assert_ne!(hash("a", &[b"bc"]), hash("ab", &[b"c"]));
        assert_ne!(*derive(b"k", "a"), *derive(b"k", "b"));
    }

    #[test]
    fn a_sealed_box_opens_for_one() {
        let (a, b) = (Identity::new(), Identity::new());
        let s = seal_to(&a.box_id(), b"key");
        assert_eq!(*a.unseal(&s).unwrap(), b"key");
        assert!(b.unseal(&s).is_err());
        assert_eq!(Identity::from_seed(&a.seed()).id(), a.id());
    }
}
