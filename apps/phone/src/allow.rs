//! A yes from the phone to something that cannot be undone. Whoever holds the phone says it
//! with a finger or the PIN: only then its secure chip signs, with a key that never leaves
//! it. Checked here, before the chat hears of it.
//!
//! The key comes in the first talk after pairing and only that one counts, until the phone
//! is forgotten.

use std::collections::BTreeMap;
use std::path::PathBuf;

use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1};
use serde_json::{json, Value};

pub struct Keys {
    file: PathBuf,
    /// Uncompressed points, in base64, by phone.
    all: BTreeMap<String, String>,
}

impl Keys {
    pub fn load(file: PathBuf) -> Keys {
        let all = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Keys { file, all }
    }

    /// `false`: this phone has another key already.
    pub fn first(&mut self, phone: &str, key: &str) -> bool {
        if let Some(k) = self.all.get(phone) {
            return k == key;
        }
        if !bytes(key).is_some_and(|k| k.len() == 65 && k[0] == 4) {
            return false;
        }
        self.all.insert(phone.into(), key.into());
        self.save();
        true
    }

    pub fn keep_only(&mut self, phones: &[String]) {
        let n = self.all.len();
        self.all.retain(|p, _| phones.contains(p));
        if self.all.len() != n {
            self.save();
        }
    }

    fn save(&self) {
        let _ = lite_core::paths::write_atomic(&self.file, json!(self.all).to_string().as_bytes());
    }
}

/// What a phone was asked to allow, and has not answered.
#[derive(Default)]
pub struct Asked(BTreeMap<u64, (String, String)>);

impl Asked {
    /// Marks the approvals among `rows`, on their way to the phone, with a number used once.
    pub fn mark(&mut self, rows: &mut [Value]) {
        for r in rows.iter_mut().filter(|r| r["what"] == "approval") {
            let Some(id) = r["ask"].as_u64() else { continue };
            if r["waits"] != true {
                self.0.remove(&id);
                continue;
            }
            let mut b = [0u8; 16];
            if SystemRandom::new().fill(&mut b).is_err() {
                continue;
            }
            let nonce: String = b.iter().map(|b| format!("{b:02x}")).collect();
            r["nonce"] = json!(nonce);
            self.0.insert(id, (nonce, r["code"].as_str().unwrap_or("").to_string()));
        }
    }

    /// The words a yes to `ask` was signed for, when it was. A yes counts once.
    pub fn allowed(&mut self, ask: u64, sign: &str, phone: &str, keys: &Keys) -> Option<String> {
        let (nonce, code) = self.0.get(&ask)?;
        let key = bytes(keys.all.get(phone)?)?;
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key).verify(words(ask, nonce, code).as_bytes(), &bytes(sign)?).ok()?;
        self.0.remove(&ask).map(|(_, code)| code)
    }
}

/// What is signed: the same on the phone (Allow.kt).
fn words(ask: u64, nonce: &str, code: &str) -> String {
    format!("lite-phone allow\n{ask}\n{nonce}\n{code}")
}

fn bytes(b64: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(b64).ok()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use base64::Engine;
    use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};

    /// A phone's chip.
    pub struct Chip(EcdsaKeyPair);

    impl Chip {
        pub fn new() -> Chip {
            let r = SystemRandom::new();
            let k = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &r).unwrap();
            Chip(EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, k.as_ref(), &r).unwrap())
        }

        pub fn key(&self) -> String {
            base64::engine::general_purpose::STANDARD.encode(self.0.public_key())
        }

        pub fn sign(&self, row: &Value) -> String {
            let w = words(row["ask"].as_u64().unwrap(), row["nonce"].as_str().unwrap(), row["code"].as_str().unwrap());
            base64::engine::general_purpose::STANDARD.encode(self.0.sign(&SystemRandom::new(), w.as_bytes()).unwrap())
        }
    }

    fn row(code: &str) -> Vec<Value> {
        vec![json!({"kind": "ask", "what": "approval", "ask": 1, "code": code, "waits": true})]
    }

    #[test]
    fn only_the_phones_own_yes_counts_and_once() {
        let d = tempfile::tempdir().unwrap();
        let mut keys = Keys::load(d.path().join("keys.json"));
        let (chip, thief) = (Chip::new(), Chip::new());
        assert!(keys.first("a", &chip.key()) && keys.first("a", &chip.key()));
        assert!(!keys.first("a", &thief.key()) && !keys.first("b", "AAAA"));
        let mut keys = Keys::load(d.path().join("keys.json"));
        let (mut asked, mut r) = (Asked::default(), row("rm a"));
        asked.mark(&mut r);
        assert_eq!(asked.allowed(1, &thief.sign(&r[0]), "a", &keys), None);
        assert_eq!(asked.allowed(1, &chip.sign(&r[0]), "b", &keys), None);
        assert_eq!(asked.allowed(1, "", "a", &keys), None);
        let sign = chip.sign(&r[0]);
        // The same number asks something else now: the old yes is not for it.
        let mut other = row("rm b");
        asked.mark(&mut other);
        assert_eq!(asked.allowed(1, &sign, "a", &keys), None);
        let sign = chip.sign(&other[0]);
        assert_eq!(asked.allowed(1, &sign, "a", &keys).as_deref(), Some("rm b"));
        assert_eq!(asked.allowed(1, &sign, "a", &keys), None);
        keys.keep_only(&[]);
        assert!(keys.first("a", &thief.key()));
    }
}
