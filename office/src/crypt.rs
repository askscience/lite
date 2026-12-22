//! Documents with a password: Office Open XML packages (MS-OFFCRYPTO, an OLE container
//! with the agile or the standard scheme) and OpenDocument packages (ODF 1.2 to 1.4, and
//! the whole-package form LibreOffice writes since 24.8).
//!
//! [`protected`] tells whether bytes are such a file, [`open`] gives the package inside
//! and a [`Lock`] that closes it again with the same password ([`Lock::seal`]), in an
//! equal or stronger scheme and with new random salts and keys every time. All of it is
//! in memory: the open package never goes to a file. A [`Lock`] shows nothing of the
//! password when it is printed, and wipes it when it goes.
//!
//! The ciphers, hashes and key derivations are RustCrypto's.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::sync::{Arc, Mutex};

use aes::cipher::{BlockCipherDecrypt, BlockModeDecrypt, BlockModeEncrypt, KeyInit, KeyIvInit};
use base64::Engine;
use sha1::{Digest, Sha1};
use sha2::{Sha256, Sha384, Sha512};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::keep;
use crate::xml::{escape, Xml};

/// Largest package taken out of a protected file.
const MAX: u64 = 1 << 30;
const MANIFEST: &str = "META-INF/manifest.xml";
const WHOLE: &str = "encrypted-package";
type Bytes = Zeroizing<Vec<u8>>;
/// A password on its way: wiped when it goes.
pub type Secret = Zeroizing<String>;

/// Why a protected document stays closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// Not the password.
    Wrong,
    /// Protected in a way that is not known here (a certificate, a cipher of the nineties).
    Unknown,
    /// Not whole, or changed by someone without the password.
    Broken,
}

impl std::fmt::Display for Closed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Closed::Wrong => "wrong password",
            Closed::Unknown => "protected in a way that is not supported",
            Closed::Broken => "the protected document is damaged",
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// An OLE container around an Office Open XML package.
    Ooxml,
    /// An OpenDocument package with encrypted entries.
    Odf,
}

/// How a protected file is closed again.
#[derive(Clone)]
pub struct Lock {
    password: Zeroizing<String>,
    kind: Kind,
    /// The whole package as one entry (LibreOffice 24.8 and later).
    whole: bool,
    /// The container's other streams: data spaces, document information.
    around: Vec<(String, Vec<u8>)>,
    /// What [`Lock::seal_quick`] works out once: a salt and the slow hash of the password.
    kept: Arc<Mutex<Option<Slow>>>,
}

/// A salt and the slow hash of the password with it.
#[derive(Clone)]
struct Slow {
    salt: [u8; 16],
    hash: Bytes,
}

impl std::fmt::Debug for Lock {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Lock({:?})", self.kind)
    }
}

impl PartialEq for Lock {
    fn eq(&self, o: &Lock) -> bool {
        self.kind == o.kind && self.whole == o.whole && *self.password == *o.password
    }
}

/// Whether `file` needs a password, and of which kind it is.
pub fn protected(file: &[u8]) -> Option<Kind> {
    if file.starts_with(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]) {
        let c = cfb::CompoundFile::open(Cursor::new(file)).ok()?;
        return (c.is_stream("/EncryptionInfo") && c.is_stream("/EncryptedPackage")).then_some(Kind::Ooxml);
    }
    if !keep::is_package(file) {
        return None;
    }
    let mut z = zip::ZipArchive::new(Cursor::new(file)).ok()?;
    let mut m = String::new();
    z.by_name(MANIFEST).ok()?.take(64 << 20).read_to_string(&mut m).ok()?;
    m.contains(":encryption-data").then_some(Kind::Odf)
}

/// Opens what needs no question: Office closes a workbook that is only marked read-only
/// with a password of its own.
pub fn open_known(file: &[u8]) -> Option<(Vec<u8>, Lock)> {
    (protected(file)? == Kind::Ooxml).then(|| open(file, "VelvetSweatshop").ok())?
}

/// The package in a protected `file`, and the lock to close it with again. Slow by
/// design (a password is hashed many thousand times): not on the window's thread.
pub fn open(file: &[u8], password: &str) -> Result<(Vec<u8>, Lock), Closed> {
    match protected(file).ok_or(Closed::Unknown)? {
        Kind::Ooxml => {
            let (package, around) = ooxml::open(file, password)?;
            Ok((package, Lock { password: Zeroizing::new(password.into()), kind: Kind::Ooxml, whole: false, around, kept: Default::default() }))
        }
        Kind::Odf => {
            let (package, whole) = odf::open(file, password)?;
            Ok((package, Lock { password: Zeroizing::new(password.into()), kind: Kind::Odf, whole, around: Vec::new(), kept: Default::default() }))
        }
    }
}

impl Lock {
    pub fn new(password: &str, kind: Kind) -> Lock {
        Lock { password: Zeroizing::new(password.into()), kind, whole: false, around: Vec::new(), kept: Default::default() }
    }

    /// The same password on a package of the other family.
    pub fn of(&self, kind: Kind) -> Lock {
        if kind == self.kind { self.clone() } else { Lock { password: self.password.clone(), kind, whole: false, around: Vec::new(), kept: Default::default() } }
    }

    /// Opens another file with the same password.
    pub fn open(&self, file: &[u8]) -> Result<(Vec<u8>, Lock), Closed> {
        open(file, &self.password)
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// `package` as a protected file.
    pub fn seal(&self, package: &[u8]) -> Result<Vec<u8>, String> {
        self.close(package, &self.slow()?)
    }

    /// The same for the copies written every few seconds: the password is hashed the first
    /// time only. The keys and vectors of the package are new every time all the same.
    pub fn seal_quick(&self, package: &[u8]) -> Result<Vec<u8>, String> {
        let mut kept = self.kept.lock().map_err(|e| e.to_string())?;
        if kept.is_none() {
            *kept = Some(self.slow()?);
        }
        let slow = kept.clone().ok_or("no key")?;
        drop(kept);
        self.close(package, &slow)
    }

    fn slow(&self) -> Result<Slow, String> {
        let salt = random()?;
        let hash = match self.kind {
            Kind::Ooxml => ooxml::slow(&salt, &self.password),
            Kind::Odf => odf::slow(&salt, &self.password, self.whole)?,
        };
        Ok(Slow { salt, hash })
    }

    fn close(&self, package: &[u8], slow: &Slow) -> Result<Vec<u8>, String> {
        match self.kind {
            Kind::Ooxml => ooxml::seal(package, slow, &self.around),
            Kind::Odf => odf::seal(package, slow, self.whole),
        }
    }
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(b)
}

fn b64(s: &str) -> Option<Vec<u8>> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(s).ok()
}

fn to64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.ct_eq(b).into()
}

/// AES in CBC over whole blocks, the key as long as it says.
fn cbc_open(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Bytes> {
    use cbc::cipher::block_padding::NoPadding;
    if data.len() % 16 != 0 {
        return None;
    }
    let v = match key.len() {
        16 => cbc::Decryptor::<aes::Aes128>::new_from_slices(key, iv).ok()?.decrypt_padded_vec::<NoPadding>(data),
        24 => cbc::Decryptor::<aes::Aes192>::new_from_slices(key, iv).ok()?.decrypt_padded_vec::<NoPadding>(data),
        32 => cbc::Decryptor::<aes::Aes256>::new_from_slices(key, iv).ok()?.decrypt_padded_vec::<NoPadding>(data),
        _ => return None,
    };
    v.ok().map(Zeroizing::new)
}

/// AES-256 in CBC, zeros up to a whole block.
fn cbc_close(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    use cbc::cipher::block_padding::NoPadding;
    let mut d = Zeroizing::new(data.to_vec());
    d.resize(data.len().next_multiple_of(16), 0);
    Ok(cbc::Encryptor::<aes::Aes256>::new_from_slices(key, iv).map_err(|e| e.to_string())?.encrypt_padded_vec::<NoPadding>(&d))
}

/// Office Open XML packages in an OLE container.
mod ooxml {
    use super::*;
    use hmac::{Hmac, Mac};

    /// What a password's hash is hashed with once more, for each of its uses.
    const VERIFIER: [u8; 8] = [0xfe, 0xa7, 0xd2, 0x76, 0x3b, 0x4b, 0x9e, 0x79];
    const VALUE: [u8; 8] = [0xd7, 0xaa, 0x0f, 0x6d, 0x30, 0x61, 0x34, 0x4e];
    const KEY: [u8; 8] = [0x14, 0x6e, 0x0b, 0xe7, 0xab, 0xac, 0xd0, 0xd6];
    const MAC_KEY: [u8; 8] = [0x5f, 0xb2, 0xad, 0x01, 0x0c, 0xb9, 0xe1, 0xf6];
    const MAC_VALUE: [u8; 8] = [0xa0, 0x67, 0x7f, 0x02, 0xb2, 0x2c, 0x84, 0x33];
    /// Office's own count, and the most the format allows.
    const SPIN: u32 = 100_000;
    const SPIN_MAX: u32 = 10_000_000;
    const SEGMENT: usize = 4096;

    #[derive(Clone, Copy, PartialEq)]
    enum Hash {
        Sha1,
        Sha256,
        Sha384,
        Sha512,
    }

    impl Hash {
        fn named(s: &str) -> Option<Hash> {
            Some(match s {
                "SHA1" | "SHA-1" => Hash::Sha1,
                "SHA256" | "SHA-256" => Hash::Sha256,
                "SHA384" | "SHA-384" => Hash::Sha384,
                "SHA512" | "SHA-512" => Hash::Sha512,
                _ => return None,
            })
        }

        fn of(self, parts: &[&[u8]]) -> Bytes {
            fn go<D: Digest>(parts: &[&[u8]]) -> Bytes {
                let mut d = D::new();
                parts.iter().for_each(|p| d.update(p));
                Zeroizing::new(d.finalize().to_vec())
            }
            match self {
                Hash::Sha1 => go::<Sha1>(parts),
                Hash::Sha256 => go::<Sha256>(parts),
                Hash::Sha384 => go::<Sha384>(parts),
                Hash::Sha512 => go::<Sha512>(parts),
            }
        }

        fn mac(self, key: &[u8], data: &[u8]) -> Vec<u8> {
            macro_rules! go {
                ($d:ty) => {{
                    let mut m = <Hmac<$d> as KeyInit>::new_from_slice(key).expect("any length");
                    m.update(data);
                    m.finalize().into_bytes().to_vec()
                }};
            }
            match self {
                Hash::Sha1 => go!(Sha1),
                Hash::Sha256 => go!(Sha256),
                Hash::Sha384 => go!(Sha384),
                Hash::Sha512 => go!(Sha512),
            }
        }
    }

    /// `v` cut or filled up to `n` bytes.
    fn fit(v: &[u8], n: usize) -> Bytes {
        let mut v = Zeroizing::new(v[..v.len().min(n)].to_vec());
        v.resize(n, 0x36);
        v
    }

    fn spun(h: Hash, salt: &[u8], password: &str, spin: u32) -> Bytes {
        let pw: Bytes = Zeroizing::new(password.encode_utf16().flat_map(u16::to_le_bytes).collect());
        let mut v = h.of(&[salt, &pw]);
        for i in 0..spin {
            v = h.of(&[&i.to_le_bytes(), &v]);
        }
        v
    }

    fn stream(c: &mut cfb::CompoundFile<Cursor<&[u8]>>, name: &str) -> Option<Vec<u8>> {
        let mut v = Vec::new();
        c.open_stream(name).ok()?.take(MAX).read_to_end(&mut v).ok()?;
        Some(v)
    }

    pub fn open(file: &[u8], password: &str) -> Result<(Vec<u8>, Vec<(String, Vec<u8>)>), Closed> {
        let mut c = cfb::CompoundFile::open(Cursor::new(file)).map_err(|_| Closed::Broken)?;
        let info = stream(&mut c, "/EncryptionInfo").ok_or(Closed::Broken)?;
        let data = stream(&mut c, "/EncryptedPackage").ok_or(Closed::Broken)?;
        let names: Vec<String> = c.walk().filter(|e| e.is_stream()).map(|e| e.path().to_string_lossy().into_owned()).collect();
        let mut around = Vec::new();
        for n in names.into_iter().filter(|n| n != "/EncryptionInfo" && n != "/EncryptedPackage") {
            let b = stream(&mut c, &n).ok_or(Closed::Broken)?;
            around.push((n, b));
        }
        let version = (u16_at(&info, 0).ok_or(Closed::Broken)?, u16_at(&info, 2).ok_or(Closed::Broken)?);
        let package = match version {
            (4, 4) => agile(info.get(8..).ok_or(Closed::Broken)?, &data, password)?,
            (2..=4, 2) => standard(&info, &data, password)?,
            _ => return Err(Closed::Unknown),
        };
        Ok((package, around))
    }

    fn u16_at(b: &[u8], i: usize) -> Option<u16> {
        Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
    }

    fn u32_at(b: &[u8], i: usize) -> Option<u32> {
        Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
    }

    /// The package's length before the encrypted bytes, checked against them.
    fn size(data: &[u8]) -> Option<usize> {
        let n = u64::from_le_bytes(data.get(..8)?.try_into().ok()?);
        (n <= (data.len() - 8) as u64).then_some(n as usize)
    }

    struct Params {
        salt: Vec<u8>,
        hash: Hash,
        hash_size: usize,
        key: usize,
        block: usize,
    }

    fn params(x: &Xml, e: usize) -> Result<Params, Closed> {
        let get = |k: &str| x.attr(e, k).ok_or(Closed::Broken);
        let num = |k: &str| get(k).and_then(|v| v.parse::<usize>().map_err(|_| Closed::Broken));
        if get("cipherAlgorithm")? != "AES" || get("cipherChaining")? != "ChainingModeCBC" {
            return Err(Closed::Unknown);
        }
        let p = Params { salt: b64(&get("saltValue")?).ok_or(Closed::Broken)?, hash: Hash::named(&get("hashAlgorithm")?).ok_or(Closed::Unknown)?, hash_size: num("hashSize")?, key: num("keyBits")? / 8, block: num("blockSize")? };
        if p.block != 16 || !matches!(p.key, 16 | 24 | 32) || p.hash_size > 64 {
            return Err(Closed::Unknown);
        }
        Ok(p)
    }

    fn agile(xml: &[u8], data: &[u8], password: &str) -> Result<Vec<u8>, Closed> {
        let s = std::str::from_utf8(xml).map_err(|_| Closed::Broken)?;
        let x = Xml::parse(s.trim_start_matches('\u{feff}').trim_end_matches('\0')).ok_or(Closed::Broken)?;
        let find = |n: &str| (0..x.els.len()).find(|e| x.local(*e) == n);
        let k = params(&x, find("keyData").ok_or(Closed::Broken)?)?;
        // Without a password entry it is closed with certificates only.
        let e = find("encryptedKey").ok_or(Closed::Unknown)?;
        let p = params(&x, e)?;
        let spin = x.attr(e, "spinCount").and_then(|v| v.parse::<u32>().ok()).filter(|n| *n <= SPIN_MAX).ok_or(Closed::Broken)?;
        let get = |e: usize, k: &str| x.attr(e, k).and_then(|v| b64(&v)).ok_or(Closed::Broken);

        let h = spun(p.hash, &p.salt, password, spin);
        let iv = fit(&p.salt, p.block);
        let part = |block: &[u8], v: &[u8]| cbc_open(&fit(&p.hash.of(&[&h, block]), p.key), &iv, v).ok_or(Closed::Broken);
        let verifier = part(&VERIFIER, &get(e, "encryptedVerifierHashInput")?)?;
        let value = part(&VALUE, &get(e, "encryptedVerifierHashValue")?)?;
        let own = p.hash.of(&[&verifier[..p.salt.len().min(verifier.len())]]);
        if value.len() < own.len() || !same(&value[..own.len()], &own) {
            return Err(Closed::Wrong);
        }
        let key = part(&KEY, &get(e, "encryptedKeyValue")?)?;
        let key = key.get(..k.key).ok_or(Closed::Broken)?;

        let iv_of = |b: &[u8]| fit(&k.hash.of(&[&k.salt, b]), k.block);
        // Nobody changed it.
        if let Some(i) = find("dataIntegrity") {
            let mac_key = cbc_open(key, &iv_of(&MAC_KEY), &get(i, "encryptedHmacKey")?).ok_or(Closed::Broken)?;
            let mac = cbc_open(key, &iv_of(&MAC_VALUE), &get(i, "encryptedHmacValue")?).ok_or(Closed::Broken)?;
            let n = k.hash_size;
            let own = k.hash.mac(mac_key.get(..n).ok_or(Closed::Broken)?, data);
            if mac.len() < own.len() || !same(&mac[..own.len()], &own) {
                return Err(Closed::Broken);
            }
        }
        let n = size(data).ok_or(Closed::Broken)?;
        let mut out = Vec::with_capacity(data.len() - 8);
        for (i, seg) in data[8..].chunks(SEGMENT).enumerate() {
            out.extend_from_slice(&cbc_open(key, &iv_of(&(i as u32).to_le_bytes()), seg).ok_or(Closed::Broken)?);
        }
        out.truncate(n);
        Ok(out)
    }

    /// AES in ECB with a SHA-1 key: Office 2007.
    fn standard(info: &[u8], data: &[u8], password: &str) -> Result<Vec<u8>, Closed> {
        let head = u32_at(info, 8).ok_or(Closed::Broken)? as usize;
        let h = info.get(12..12 + head).ok_or(Closed::Broken)?;
        let v = info.get(12 + head..).ok_or(Closed::Broken)?;
        let (cipher, bits) = (u32_at(h, 8).ok_or(Closed::Broken)?, u32_at(h, 16).ok_or(Closed::Broken)?);
        let len = match (cipher, bits) {
            (0x660e | 0, 128) => 16,
            (0x660f, 192) => 24,
            (0x6610, 256) => 32,
            _ => return Err(Closed::Unknown),
        };
        if u32_at(v, 0) != Some(16) {
            return Err(Closed::Broken);
        }
        let (salt, verifier, value) = (v.get(4..20).ok_or(Closed::Broken)?, v.get(20..36).ok_or(Closed::Broken)?, v.get(40..72).ok_or(Closed::Broken)?);
        let h = Hash::Sha1.of(&[&spun(Hash::Sha1, salt, password, 50_000), &0u32.to_le_bytes()]);
        let pad = |b: u8| {
            let mut x = Zeroizing::new([b; 64]);
            x.iter_mut().zip(h.iter()).for_each(|(x, h)| *x ^= h);
            Hash::Sha1.of(&[&x[..]])
        };
        let mut key = pad(0x36);
        key.extend_from_slice(&pad(0x5c));
        let key = &key[..len];
        let (verifier, value) = (ecb_open(key, verifier).ok_or(Closed::Broken)?, ecb_open(key, value).ok_or(Closed::Broken)?);
        if !same(&value[..20], &Hash::Sha1.of(&[&verifier])) {
            return Err(Closed::Wrong);
        }
        let n = size(data).ok_or(Closed::Broken)?;
        let whole = (data.len() - 8) / 16 * 16;
        let mut out = ecb_open(key, &data[8..8 + whole]).ok_or(Closed::Broken)?.to_vec();
        if n > out.len() {
            return Err(Closed::Broken);
        }
        out.truncate(n);
        Ok(out)
    }

    fn ecb_open(key: &[u8], data: &[u8]) -> Option<Bytes> {
        fn go<C: BlockCipherDecrypt + KeyInit>(key: &[u8], v: &mut [u8]) -> Option<()> {
            let c = C::new_from_slice(key).ok()?;
            for b in v.chunks_exact_mut(16) {
                c.decrypt_block(b.try_into().ok()?);
            }
            Some(())
        }
        let mut v = Zeroizing::new(data.to_vec());
        match key.len() {
            16 => go::<aes::Aes128>(key, &mut v)?,
            24 => go::<aes::Aes192>(key, &mut v)?,
            _ => go::<aes::Aes256>(key, &mut v)?,
        }
        Some(v)
    }

    pub fn slow(salt: &[u8], password: &str) -> Bytes {
        spun(Hash::Sha512, salt, password, SPIN)
    }

    /// The agile scheme as Office 2016 writes it: AES-256, SHA-512.
    pub fn seal(package: &[u8], slow: &Slow, around: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
        let h = Hash::Sha512;
        let key_salt: [u8; 16] = random()?;
        let (salt, pw) = (&slow.salt, &slow.hash);
        let (key, verifier, mac_key) = (Zeroizing::new(random::<32>()?), Zeroizing::new(random::<16>()?), Zeroizing::new(random::<64>()?));
        let part = |block: &[u8], v: &[u8]| cbc_close(&fit(&h.of(&[pw, block]), 32), salt, v).map(|v| to64(&v));
        let iv_of = |b: &[u8]| fit(&h.of(&[&key_salt, b]), 16);

        let mut data = (package.len() as u64).to_le_bytes().to_vec();
        for (i, seg) in package.chunks(SEGMENT).enumerate() {
            data.extend(cbc_close(&key[..], &iv_of(&(i as u32).to_le_bytes()), seg)?);
        }
        let mac = h.mac(&mac_key[..], &data);
        let common = "saltSize=\"16\" blockSize=\"16\" keyBits=\"256\" hashSize=\"64\" cipherAlgorithm=\"AES\" cipherChaining=\"ChainingModeCBC\" hashAlgorithm=\"SHA512\"";
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<encryption xmlns=\"http://schemas.microsoft.com/office/2006/encryption\" xmlns:p=\"http://schemas.microsoft.com/office/2006/keyEncryptor/password\" xmlns:c=\"http://schemas.microsoft.com/office/2006/keyEncryptor/certificate\"><keyData {common} saltValue=\"{}\"/><dataIntegrity encryptedHmacKey=\"{}\" encryptedHmacValue=\"{}\"/><keyEncryptors><keyEncryptor uri=\"http://schemas.microsoft.com/office/2006/keyEncryptor/password\"><p:encryptedKey spinCount=\"{SPIN}\" {common} saltValue=\"{}\" encryptedVerifierHashInput=\"{}\" encryptedVerifierHashValue=\"{}\" encryptedKeyValue=\"{}\"/></keyEncryptor></keyEncryptors></encryption>",
            to64(&key_salt),
            to64(&cbc_close(&key[..], &iv_of(&MAC_KEY), &mac_key[..])?),
            to64(&cbc_close(&key[..], &iv_of(&MAC_VALUE), &mac)?),
            to64(salt),
            part(&VERIFIER, &verifier[..])?,
            part(&VALUE, &h.of(&[&verifier[..]]))?,
            part(&KEY, &key[..])?,
        );
        let mut info = vec![4, 0, 4, 0, 0x40, 0, 0, 0];
        info.extend_from_slice(xml.as_bytes());

        let io = |e: std::io::Error| e.to_string();
        let mut c = cfb::CompoundFile::create_with_version(cfb::Version::V3, Cursor::new(Vec::new())).map_err(io)?;
        let spaces;
        let around = if around.iter().any(|a| a.0.contains("DataSpaces")) {
            around
        } else {
            spaces = around.iter().cloned().chain(data_spaces()).collect::<Vec<_>>();
            &spaces
        };
        for (name, b) in around.iter().map(|(n, b)| (n.as_str(), b.as_slice())).chain([("/EncryptionInfo", info.as_slice()), ("/EncryptedPackage", data.as_slice())]) {
            if let Some(dir) = std::path::Path::new(name).parent() {
                c.create_storage_all(dir).map_err(io)?;
            }
            c.create_stream(name).map_err(io)?.write_all(b).map_err(io)?;
        }
        c.flush().map_err(io)?;
        Ok(c.into_inner().into_inner())
    }

    /// The streams that say how the package is wrapped (MS-OFFCRYPTO 2.1): the same in
    /// every file.
    fn data_spaces() -> Vec<(String, Vec<u8>)> {
        let text = |s: &str| {
            let mut v: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let mut out = (v.len() as u32).to_le_bytes().to_vec();
            v.resize(v.len().next_multiple_of(4), 0);
            out.append(&mut v);
            out
        };
        let n = |v: u32| v.to_le_bytes().to_vec();
        let version = [n(1), n(1), n(1)].concat();
        let entry = [n(1), n(0), text("EncryptedPackage"), text("StrongEncryptionDataSpace")].concat();
        let id = text("{FF9A3F03-56EF-4613-BDD5-5A41C1D07246}");
        let head = [n(1), id].concat();
        vec![
            ("/\u{6}DataSpaces/Version".into(), [text("Microsoft.Container.DataSpaces"), version.clone()].concat()),
            ("/\u{6}DataSpaces/DataSpaceMap".into(), [n(8), n(1), n(entry.len() as u32 + 4), entry].concat()),
            ("/\u{6}DataSpaces/DataSpaceInfo/StrongEncryptionDataSpace".into(), [n(8), n(1), text("StrongEncryptionTransform")].concat()),
            ("/\u{6}DataSpaces/TransformInfo/StrongEncryptionTransform/\u{6}Primary".into(), [n(head.len() as u32 + 4), head, text("Microsoft.Container.EncryptionTransform"), version, n(0), n(0), n(0), n(4)].concat()),
        ]
    }
}

/// OpenDocument packages.
mod odf {
    use super::*;
    use aes_gcm::aead::Aead;

    const AES: &str = "http://www.w3.org/2001/04/xmlenc#aes256-cbc";
    const GCM: &str = "http://www.w3.org/2009/xmlenc11#aes256-gcm";
    const SHA256: &str = "http://www.w3.org/2000/09/xmldsig#sha256";
    const SHA256_1K: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0#sha256-1k";
    const ARGON2: &str = "urn:org:documentfoundation:names:experimental:office:manifest:argon2id";
    const LOEXT: &str = "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
    /// LibreOffice's own counts: one derivation for the file, so a slow one.
    const ROUNDS: u32 = 100_000;
    const ROUNDS_MAX: u32 = 10_000_000;

    #[derive(Clone, Copy, PartialEq)]
    enum Cipher {
        Cbc,
        Gcm,
        Blowfish,
    }

    #[derive(Clone, PartialEq)]
    enum Derive {
        Pbkdf2(u32),
        /// Passes, KiB, lanes.
        Argon2(u32, u32, u32),
    }

    #[derive(Clone)]
    struct Entry {
        name: String,
        size: u64,
        cipher: Cipher,
        iv: Vec<u8>,
        derive: Derive,
        salt: Vec<u8>,
        key: usize,
        /// The hash of the password: SHA-256, or SHA-1 before ODF 1.2.
        strong: Option<bool>,
        check: Option<(bool, Vec<u8>)>,
    }

    fn entries(m: &str) -> Result<Vec<Entry>, Closed> {
        let x = Xml::parse(m).ok_or(Closed::Broken)?;
        let kid = |e: usize, n: &str| x.children(e).find(|c| x.local(*c) == n);
        let get = |e: usize, k: &str| crate::xml::attrs(x.tag(e)).find(|a| a.0.rsplit(':').next() == Some(k)).map(|a| crate::xml::unescape(a.1).into_owned());
        let mut out = Vec::new();
        for f in (0..x.els.len()).filter(|e| x.local(*e) == "file-entry") {
            let Some(d) = kid(f, "encryption-data") else { continue };
            let (a, k) = (kid(d, "algorithm").ok_or(Closed::Broken)?, kid(d, "key-derivation").ok_or(Closed::Broken)?);
            let cipher = match get(a, "algorithm-name").as_deref() {
                Some("Blowfish CFB" | "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0#blowfish") => Cipher::Blowfish,
                Some(AES) => Cipher::Cbc,
                Some(GCM) => Cipher::Gcm,
                _ => return Err(Closed::Unknown),
            };
            let num = |k_: &str| get(k, k_).and_then(|v| v.parse::<u32>().ok());
            let derive = match get(k, "key-derivation-name").as_deref() {
                Some("PBKDF2" | "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0#pbkdf2") => Derive::Pbkdf2(num("iteration-count").filter(|n| (1..=ROUNDS_MAX).contains(n)).ok_or(Closed::Broken)?),
                Some(ARGON2 | "urn:oasis:names:tc:opendocument:xmlns:manifest:1.5#argon2id") => {
                    let v = (num("argon2-iterations"), num("argon2-memory"), num("argon2-lanes"));
                    // As much as LibreOffice takes, within what a small machine has.
                    let (Some(t @ 1..=32), Some(m @ 8..=1_048_576), Some(p @ 1..=32)) = v else { return Err(Closed::Unknown) };
                    Derive::Argon2(t, m, p)
                }
                _ => return Err(Closed::Unknown),
            };
            let strong = kid(d, "start-key-generation").and_then(|s| get(s, "start-key-generation-name")).map(|n| n.ends_with("sha256"));
            let check = match (get(d, "checksum-type").as_deref(), get(d, "checksum")) {
                (Some(SHA256_1K), Some(c)) => Some((true, b64(&c).ok_or(Closed::Broken)?)),
                (Some("SHA1/1K" | "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0#sha1-1k"), Some(c)) => Some((false, b64(&c).ok_or(Closed::Broken)?)),
                _ => None,
            };
            out.push(Entry {
                name: get(f, "full-path").ok_or(Closed::Broken)?,
                size: get(f, "size").and_then(|v| v.parse().ok()).unwrap_or(0),
                cipher,
                iv: get(a, "initialisation-vector").and_then(|v| b64(&v)).ok_or(Closed::Broken)?,
                derive,
                salt: get(k, "salt").and_then(|v| b64(&v)).ok_or(Closed::Broken)?,
                key: num("key-size").map_or(if cipher == Cipher::Blowfish { 16 } else { 32 }, |n| n as usize),
                strong,
                check,
            });
        }
        Ok(out)
    }

    fn start(password: &str, strong: bool) -> Bytes {
        Zeroizing::new(if strong { Sha256::digest(password.as_bytes()).to_vec() } else { Sha1::digest(password.as_bytes()).to_vec() })
    }

    /// SHA-1 as OpenOffice and LibreOffice before 6.2 made it (tdf#114939): with 52 to 55
    /// bytes in the last block the length went to a block of its own though it had room.
    /// Files closed then need it still, and LibreOffice tries it too. `None` where both
    /// come out the same.
    pub fn old_sha1(data: &[u8]) -> Option<Bytes> {
        if !(52..=55).contains(&(data.len() % 64)) {
            return None;
        }
        let mut v = Zeroizing::new(data.to_vec());
        v.push(0x80);
        v.resize(data.len().next_multiple_of(64) + 56, 0);
        v.extend((data.len() as u64 * 8).to_be_bytes());
        let mut state = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0];
        sha1::block_api::compress(&mut state, v.as_chunks::<64>().0);
        Some(Zeroizing::new(state.iter().flat_map(|w| w.to_be_bytes()).collect()))
    }

    fn derived(e: &Entry, start: &[u8]) -> Result<Bytes, Closed> {
        if !(16..=56).contains(&e.key) || e.cipher != Cipher::Blowfish && e.key != 32 {
            return Err(Closed::Unknown);
        }
        let mut key = Zeroizing::new(vec![0; e.key]);
        match e.derive {
            Derive::Pbkdf2(n) => pbkdf2::pbkdf2_hmac::<Sha1>(start, &e.salt, n, &mut key),
            Derive::Argon2(t, m, p) => {
                let p = argon2::Params::new(m, t, p, Some(e.key)).map_err(|_| Closed::Unknown)?;
                argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, p).hash_password_into(start, &e.salt, &mut key).map_err(|_| Closed::Broken)?;
            }
        }
        Ok(key)
    }

    /// An entry's bytes, still deflated; `None` when the key is not the one.
    fn plain(e: &Entry, key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
        let mut v = match e.cipher {
            Cipher::Cbc => {
                let v = cbc_open(key, &e.iv, data)?.to_vec();
                // The last byte says how many are filling.
                let n = *v.last()? as usize;
                if n == 0 || n > 16 {
                    return None;
                }
                v[..v.len() - n].to_vec()
            }
            Cipher::Gcm => {
                // The vector comes first, the tag last.
                let (iv, rest) = data.split_at_checked(12)?;
                if iv != e.iv {
                    return None;
                }
                return aes_gcm::Aes256Gcm::new_from_slice(key).ok()?.decrypt(iv.try_into().ok()?, rest).ok();
            }
            Cipher::Blowfish => {
                let mut v = data.to_vec();
                cfb_mode::BufDecryptor::<blowfish::Blowfish>::new_from_slices(key, &e.iv).ok()?.decrypt(&mut v);
                v
            }
        };
        let (strong, sum) = e.check.as_ref()?;
        let head = &v[..v.len().min(1024)];
        let right = |head: &[u8]| {
            let own = if *strong { Sha256::digest(head).to_vec() } else { Sha1::digest(head).to_vec() };
            same(&own, sum) || !strong && old_sha1(head).is_some_and(|o| same(&o, sum))
        };
        if !right(head) {
            // Some programs left the filling in.
            if e.cipher != Cipher::Cbc {
                return None;
            }
            v = cbc_open(key, &e.iv, data)?.to_vec();
            let head = &v[..v.len().min(1024)];
            return right(head).then_some(v);
        }
        Some(v)
    }

    fn inflate(v: &[u8], size: u64) -> Result<Vec<u8>, Closed> {
        let mut out = Vec::new();
        let most = if size > 0 { size.min(MAX) } else { MAX };
        flate2::read::DeflateDecoder::new(v).take(most + 1).read_to_end(&mut out).map_err(|_| Closed::Broken)?;
        if size > 0 && out.len() as u64 != size {
            return Err(Closed::Broken);
        }
        Ok(out)
    }

    pub fn open(file: &[u8], password: &str) -> Result<(Vec<u8>, bool), Closed> {
        let mut parts = keep::parts(file).ok_or(Closed::Broken)?;
        let m = parts.get(MANIFEST).and_then(|m| String::from_utf8(m.clone()).ok()).ok_or(Closed::Broken)?;
        let list = entries(&m)?;
        // The first one says whether the password is right, and how it was hashed: some
        // files do not say, or say it wrong.
        let first = list.iter().filter(|e| parts.contains_key(&e.name)).min_by_key(|e| parts[&e.name].len()).cloned().ok_or(Closed::Broken)?;
        let guess = first.strong.unwrap_or(first.cipher != Cipher::Blowfish);
        let mut hash = None;
        for s in [Some(start(password, guess)), Some(start(password, !guess)), old_sha1(password.as_bytes())].into_iter().flatten() {
            let k = derived(&first, &s)?;
            if plain(&first, &k, &parts[&first.name]).is_some() {
                hash = Some(s);
                break;
            }
        }
        let hash = hash.ok_or(Closed::Wrong)?;
        // A key for every salt, on as many cores as there are.
        let mut salts: Vec<&Entry> = Vec::new();
        for e in &list {
            if !salts.iter().any(|s| s.salt == e.salt && s.derive == e.derive && s.key == e.key) {
                salts.push(e);
            }
        }
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
        let keys: Vec<Result<Bytes, Closed>> = std::thread::scope(|t| {
            let (hash, salts) = (&hash, &salts);
            let work: Vec<_> = (0..cores).map(|c| t.spawn(move || salts.iter().skip(c).step_by(cores).map(|e| derived(e, hash)).collect::<Vec<_>>())).collect();
            let mut all: Vec<_> = work.into_iter().map(|w| w.join().unwrap_or_default().into_iter()).collect();
            (0..salts.len()).map(|i| all[i % cores].next().unwrap_or(Err(Closed::Broken))).collect()
        });
        for e in &list {
            let Some(data) = parts.get(&e.name) else { continue };
            let i = salts.iter().position(|s| s.salt == e.salt && s.derive == e.derive && s.key == e.key).unwrap_or(0);
            let key = keys[i].as_ref().map_err(|e| *e)?;
            let v = if data.is_empty() { Vec::new() } else { plain(e, key, data).ok_or(Closed::Broken)? };
            let v = if v.is_empty() || v.starts_with(b"PK\x03\x04") { v } else { inflate(&v, e.size)? };
            if e.name == WHOLE {
                return if keep::is_package(&v) { Ok((v, true)) } else { Err(Closed::Broken) };
            }
            parts.insert(e.name.clone(), v);
        }
        parts.insert(MANIFEST.into(), bare(&m).ok_or(Closed::Broken)?.into_bytes());
        Ok((keep::write_package(&parts).ok_or(Closed::Broken)?, false))
    }

    /// The manifest without what it says of the encryption.
    fn bare(m: &str) -> Option<String> {
        let x = Xml::parse(m)?;
        let mut e = crate::xml::Edits::default();
        for f in (0..x.els.len()).filter(|e| x.local(*e) == "file-entry") {
            let Some(d) = x.children(f).find(|c| x.local(*c) == "encryption-data") else { continue };
            let r = x.range(d);
            e.put(r.0, r.1, "");
            let (a, b) = x.els[f].open;
            e.put(a, b, crate::xml::set_attr(x.tag(f), "manifest:size", None));
        }
        e.apply(m)
    }

    fn deflate(v: &[u8]) -> Result<Vec<u8>, String> {
        let mut d = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        d.write_all(v).and_then(|_| d.finish()).map_err(|e| e.to_string())
    }

    /// The key of a new file: AES-256, by Argon2 for the whole-package form.
    pub fn slow(salt: &[u8], password: &str, whole: bool) -> Result<Bytes, String> {
        let e = Entry {
            name: String::new(),
            size: 0,
            cipher: if whole { Cipher::Gcm } else { Cipher::Cbc },
            iv: Vec::new(),
            derive: if whole { Derive::Argon2(3, 1 << 16, 4) } else { Derive::Pbkdf2(ROUNDS) },
            salt: salt.to_vec(),
            key: 32,
            strong: Some(true),
            check: None,
        };
        derived(&e, &start(password, true)).map_err(|e| e.to_string())
    }

    pub fn seal(package: &[u8], slow: &Slow, whole: bool) -> Result<Vec<u8>, String> {
        let (salt, key) = (&slow.salt, &slow.hash);
        let parts = keep::parts(package).ok_or("not a package")?;
        let mime = parts.get("mimetype").and_then(|m| String::from_utf8(m.clone()).ok()).unwrap_or_default();
        let mut out: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        if !mime.is_empty() {
            out.insert("mimetype".into(), mime.clone().into_bytes());
        }
        if whole {
            let c = aes_gcm::Aes256Gcm::new_from_slice(key).map_err(|e| e.to_string())?;
            let iv = random::<12>()?;
            let mut data = iv.to_vec();
            data.extend(c.encrypt((&iv).into(), deflate(package)?.as_slice()).map_err(|e| e.to_string())?);
            out.insert(WHOLE.into(), data);
            let m = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.4\" xmlns:loext=\"{LOEXT}\"><manifest:file-entry manifest:full-path=\"{WHOLE}\" manifest:media-type=\"{}\" manifest:size=\"{}\"><manifest:encryption-data><manifest:algorithm manifest:algorithm-name=\"{GCM}\" manifest:initialisation-vector=\"{}\"/><manifest:start-key-generation manifest:start-key-generation-name=\"http://www.w3.org/2001/04/xmlenc#sha256\" manifest:key-size=\"32\"/><manifest:key-derivation manifest:key-derivation-name=\"{ARGON2}\" loext:argon2-iterations=\"3\" loext:argon2-memory=\"65536\" loext:argon2-lanes=\"4\" manifest:salt=\"{}\" manifest:key-size=\"32\"/></manifest:encryption-data></manifest:file-entry></manifest:manifest>",
                escape(&mime), package.len(), to64(&iv), to64(salt)
            );
            out.insert(MANIFEST.into(), m.into_bytes());
            return keep::write_package(&out).ok_or_else(|| "no package".into());
        }
        // One key for the file, a vector for every entry.
        let m = parts.get(MANIFEST).and_then(|m| std::str::from_utf8(m).ok()).ok_or("no manifest")?;
        let x = Xml::parse(m).ok_or("no manifest")?;
        let listed = |n: &str| (0..x.els.len()).find(|e| x.local(*e) == "file-entry" && x.attr(*e, "manifest:full-path").as_deref() == Some(n));
        let mut edits = crate::xml::Edits::default();
        let mut more = String::new();
        for (name, data) in &parts {
            if name == "mimetype" || name.starts_with("META-INF/") || name.ends_with('/') {
                out.entry(name.clone()).or_insert_with(|| data.clone());
                continue;
            }
            let mut v = deflate(data)?;
            // Filled up as XML Encryption says: the last byte counts the filling.
            let sum = Sha256::digest(&v[..v.len().min(1024)]).to_vec();
            let n = 16 - v.len() % 16;
            let fill = random::<16>()?;
            v.extend_from_slice(&fill[..n - 1]);
            v.push(n as u8);
            let iv = random::<16>()?;
            out.insert(name.clone(), cbc_close(key, &iv, &v)?);
            let how = format!(
                "<manifest:encryption-data manifest:checksum-type=\"{SHA256_1K}\" manifest:checksum=\"{}\"><manifest:algorithm manifest:algorithm-name=\"{AES}\" manifest:initialisation-vector=\"{}\"/><manifest:start-key-generation manifest:start-key-generation-name=\"{SHA256}\" manifest:key-size=\"32\"/><manifest:key-derivation manifest:key-derivation-name=\"PBKDF2\" manifest:key-size=\"32\" manifest:iteration-count=\"{ROUNDS}\" manifest:salt=\"{}\"/></manifest:encryption-data>",
                to64(&sum), to64(&iv), to64(salt)
            );
            match listed(name) {
                Some(f) => {
                    let tag = crate::xml::set_attr(x.tag(f), "manifest:size", Some(&data.len().to_string()));
                    let r = x.range(f);
                    edits.put(r.0, r.1, format!("{}>{how}</{}>", tag.trim_end_matches('>').trim_end_matches('/').trim_end(), x.name(f)));
                }
                None => more.push_str(&format!("<manifest:file-entry manifest:full-path=\"{}\" manifest:media-type=\"\" manifest:size=\"{}\">{how}</manifest:file-entry>", escape(name), data.len())),
            }
        }
        if !more.is_empty() {
            edits.insert(x.els[0].close.0, more);
        }
        out.insert(MANIFEST.into(), edits.apply(m).ok_or("no manifest")?.into_bytes());
        keep::write_package(&out).ok_or_else(|| "no package".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn odt() -> Vec<u8> {
        let mut p: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (n, d) in [
            ("mimetype", "application/vnd.oasis.opendocument.text".to_string()),
            ("content.xml", format!("<x>{}</x>", "secret words ".repeat(900))),
            ("odd.bin", "\u{1}\u{2}".into()),
            ("empty", String::new()),
            (MANIFEST, r#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml" x="1"/></manifest:manifest>"#.into()),
        ] {
            p.insert(n.into(), d.into_bytes());
        }
        keep::write_package(&p).unwrap()
    }

    #[test]
    fn office_packages_there_and_back() {
        for n in [0usize, 1, 15, 16, 4096, 10_000] {
            let package: Vec<u8> = (0..n).map(|i| (i * 7) as u8).collect();
            let lock = Lock::new("p\u{e4}ss \u{1f512}", Kind::Ooxml);
            let file = lock.seal(&package).unwrap();
            assert_eq!(protected(&file), Some(Kind::Ooxml));
            assert!(!file.windows(24).any(|w| n > 100 && package.windows(24).take(9).any(|p| p == w)));
            let (back, l) = open(&file, "p\u{e4}ss \u{1f512}").unwrap();
            assert!(back == package && l == lock, "{n}");
            assert_eq!(open(&file, "pass").unwrap_err(), Closed::Wrong);
            // The container's own streams stay.
            assert_eq!(l.around.len(), 4);
        }
        let a = Lock::new("x", Kind::Ooxml);
        assert_ne!(a.seal(b"one").unwrap(), a.seal(b"one").unwrap(), "new keys every time");
        assert_eq!(format!("{:?}", Lock::new("hidden", Kind::Odf)), "Lock(Odf)");
    }

    #[test]
    fn a_changed_file_does_not_open() {
        let mut file = Lock::new("x", Kind::Ooxml).seal(&[7; 9000]).unwrap();
        let mut c = cfb::CompoundFile::open(Cursor::new(&mut file)).unwrap();
        let mut d = Vec::new();
        c.open_stream("/EncryptedPackage").unwrap().read_to_end(&mut d).unwrap();
        drop(c);
        let at = file.windows(32).position(|w| w == &d[600..632]).unwrap();
        file[at] ^= 1;
        assert_eq!(open(&file, "x").unwrap_err(), Closed::Broken);
    }

    #[test]
    fn opendocument_packages_there_and_back() {
        let was = keep::parts(&odt()).unwrap();
        for whole in [false, true] {
            let lock = Lock { whole, ..Lock::new("p\u{e4}ss", Kind::Odf) };
            let file = lock.seal(&odt()).unwrap();
            assert_eq!(protected(&file), Some(Kind::Odf));
            assert!(!file.windows(12).any(|w| w == b"secret words"));
            let (back, l) = open(&file, "p\u{e4}ss").unwrap();
            assert!(l == lock);
            let p = keep::parts(&back).unwrap();
            for (n, d) in &was {
                if n != MANIFEST {
                    assert_eq!(&p[n], d, "{n} {whole}");
                }
            }
            let m = std::str::from_utf8(&p[MANIFEST]).unwrap();
            assert!(m.contains("x=\"1\"") && !m.contains("encryption-data"), "{m}");
            assert!(protected(&back).is_none());
            assert_eq!(open(&file, "pass").unwrap_err(), Closed::Wrong);
            let (a, b) = (lock.seal_quick(&odt()).unwrap(), lock.seal_quick(&odt()).unwrap());
            assert!(a != b && open(&a, "p\u{e4}ss").is_ok() && open(&b, "p\u{e4}ss").is_ok());
        }
    }

    #[test]
    fn the_hash_of_old_programs() {
        let hex = |s: &str| odf::old_sha1(s.as_bytes()).map(|h| h.iter().map(|b| format!("{b:02x}")).collect::<String>());
        assert_eq!(hex("1012345678901234567890123456789012345678901234567890").as_deref(), Some("90a461ee9cc69cedaeb25c2dc5cc62544ebd5241"));
        assert!(hex(&"1".repeat(51)).is_none() && hex(&"1".repeat(55)).is_some() && hex(&"1".repeat(56)).is_none());
    }

    /// Files of other programs whose passwords their tests tell: `LITE_CRYPT_FILES`, a
    /// folder with the ones named here (Apache POI and LibreOffice test data).
    #[test]
    #[ignore = "needs the files"]
    fn files_of_other_programs() {
        let dir = std::path::PathBuf::from(std::env::var_os("LITE_CRYPT_FILES").unwrap());
        let long = "1012345678901234567890123456789012345678901234567890";
        for (name, pw) in [
            ("60320-protected.xlsx", "Test001!!"),
            ("protect.xlsx", "VelvetSweatshop"),
            ("protected_agile.docx", "VelvetSweatshop"),
            ("protected_sha512.xlsx", "this is a test"),
            ("protected_passtika.xlsx", "tika"),
            ("bug53475-password-is-pass.docx", "pass"),
            ("bug53475-password-is-solrcell.docx", "solrcell"),
            ("password.ods", "test"),
            ("passwordOld.ods", "test"),
            ("passwordWrongSHA.ods", "test"),
            ("sha1_correct.odt", long),
            ("sha1_wrong.odt", long),
        ] {
            let Ok(b) = std::fs::read(dir.join(name)) else {
                eprintln!("{name}: not there");
                continue;
            };
            let t = std::time::Instant::now();
            match open(&b, pw) {
                Err(e) => eprintln!("{name}: {e}"),
                Ok((p, l)) => {
                    let ms = t.elapsed().as_millis();
                    let n = keep::parts(&p).map_or(0, |p| p.len());
                    let again = open(&l.seal(&p).unwrap(), pw).unwrap().0;
                    let all = |b: &[u8]| keep::parts(b).unwrap().into_iter().filter(|p| p.0 != MANIFEST).collect::<Vec<_>>();
                    let same = all(&again) == all(&p);
                    eprintln!("{name}: {n} parts in {ms} ms, again {same}, wrong password: {:?}", open(&b, "nonsense").err());
                }
            }
        }
    }
}
