//! CardDAV password encryption at rest, the same scheme Mail uses.
//!
//! Passwords are stored as `enc:v1:<hex(nonce || AES-256-GCM ciphertext)>`.
//! The 32-byte key lives where the app puts it ([`set_key_file`]; lite-contacts:
//! `~/.local/share/lite/contacts/contacts.key`, mode 0600), else at
//! `SHINY_CONTACTS_KEY_FILE` or `data/contacts.key`; it is generated on first use.

use std::io::Write;
use std::path::PathBuf;

use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use lite_compat::errors::AppError;

const PREFIX: &str = "enc:v1:";
const KEY_LEN: usize = 32;
const TAG_LEN: usize = 16;

/// Where the key lives, when the app set it ([`set_key_file`]).
static KEY_FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Puts the key file at `path` (lite-contacts: next to its database). Call it
/// once, before the first password is stored or read.
pub fn set_key_file(path: PathBuf) {
    let _ = KEY_FILE.set(path);
}

fn key_path() -> PathBuf {
    if let Some(p) = KEY_FILE.get() {
        return p.clone();
    }
    std::env::var("SHINY_CONTACTS_KEY_FILE")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("data/contacts.key"))
}

fn read_key_file(path: &std::path::Path) -> Result<[u8; KEY_LEN], AppError> {
    let bytes = std::fs::read(path)
        .map_err(|e| AppError::Internal(format!("contacts key {}: {e}", path.display())))?;
    if bytes.len() != KEY_LEN {
        return Err(AppError::Internal(format!(
            "contacts key {} must be {KEY_LEN} bytes",
            path.display()
        )));
    }
    let mut key = [0u8; KEY_LEN];
    key.copy_from_slice(&bytes);
    Ok(key)
}

fn key_bytes() -> Result<[u8; KEY_LEN], AppError> {
    let path = key_path();
    if path.exists() {
        return read_key_file(&path);
    }
    let mut key = [0u8; KEY_LEN];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| AppError::Internal("contacts key generation failed".into()))?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| AppError::Internal(format!("contacts key dir: {e}")))?;
        }
    }
    // `create_new` makes concurrent first-use races safe: the loser re-reads.
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(mut file) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
            }
            file.write_all(&key)
                .map_err(|e| AppError::Internal(format!("contacts key write: {e}")))?;
            Ok(key)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => read_key_file(&path),
        Err(e) => Err(AppError::Internal(format!("contacts key create: {e}"))),
    }
}

fn aead() -> Result<LessSafeKey, AppError> {
    let key = key_bytes()?;
    let unbound = UnboundKey::new(&AES_256_GCM, &key)
        .map_err(|_| AppError::Internal("contacts key rejected".into()))?;
    Ok(LessSafeKey::new(unbound))
}

/// Whether a stored value is already in the encrypted envelope.
pub fn is_encrypted(stored: &str) -> bool {
    stored.starts_with(PREFIX)
}

/// Encrypt a password for storage. The empty string stays empty (accounts may
/// legitimately have no password yet). Returns an `AppError` when the key is
/// unavailable or unusable — never silently falls back to plaintext.
pub fn encrypt(plain: &str) -> Result<String, AppError> {
    if plain.is_empty() {
        return Ok(String::new());
    }
    let key = aead()?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce_bytes)
        .map_err(|_| AppError::Internal("contacts nonce failed".into()))?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut in_out = plain.as_bytes().to_vec();
    key.seal_in_place_append_tag(nonce, Aad::empty(), &mut in_out)
        .map_err(|_| AppError::Internal("contacts encryption failed".into()))?;
    let mut out = Vec::with_capacity(NONCE_LEN + in_out.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&in_out);
    Ok(format!("{PREFIX}{}", hex::encode(out)))
}

/// Decrypt a stored password. Non-prefixed values are legacy plaintext and are
/// returned unchanged (the caller re-saves them through [`encrypt`]).
pub fn decrypt(stored: &str) -> Result<String, AppError> {
    let Some(hexed) = stored.strip_prefix(PREFIX) else {
        return Ok(stored.to_string());
    };
    let raw = hex::decode(hexed).map_err(|_| AppError::Internal("contacts secret is corrupt".into()))?;
    if raw.len() < NONCE_LEN + TAG_LEN {
        return Err(AppError::Internal("contacts secret is corrupt".into()));
    }
    let key = aead()?;
    let (nonce_bytes, ciphertext) = raw.split_at(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce_bytes)
        .map_err(|_| AppError::Internal("contacts secret is corrupt".into()))?;
    let mut buf = ciphertext.to_vec();
    let plain = key
        .open_in_place(nonce, Aad::empty(), &mut buf)
        .map_err(|_| AppError::Internal("contacts secret could not be decrypted".into()))?;
    String::from_utf8(plain.to_vec())
        .map_err(|_| AppError::Internal("contacts secret is not UTF-8".into()))
}

/// Point the key file at a per-run temporary file (tests only; one path for
/// every test, since the variable is process-wide).
#[cfg(test)]
pub fn use_test_key() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let path = std::env::temp_dir().join(format!("contacts-key-test-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        std::env::set_var("SHINY_CONTACTS_KEY_FILE", &path);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_with_a_key_file() {
        use_test_key();
        let enc = encrypt("s3cret").unwrap();
        assert!(is_encrypted(&enc));
        assert_ne!(enc, "s3cret");
        assert_eq!(decrypt(&enc).unwrap(), "s3cret");
        assert_eq!(encrypt("").unwrap(), "");
        assert_eq!(decrypt("legacy").unwrap(), "legacy");
    }
}
