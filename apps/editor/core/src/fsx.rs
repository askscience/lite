//! Files on disk: the home sandbox, text decoding (encoding, BOM, line
//! endings) and atomic writes.
//!
//! Plain blocking file calls: a read or a write is one system call or two,
//! done where it is asked for (the window and the MCP server have no runtime).
//!
//! Every path the assistant gives is home-relative (`~/` and an
//! absolute path inside the home are accepted too). It is resolved like the
//! Files plugin does: no `..`, and existing symlinks are canonicalized and must
//! stay inside the home.

use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use lite_compat::errors::AppError;

/// Largest file the editor opens. The window handles a few MB comfortably.
pub const MAX_OPEN_BYTES: u64 = 16 * 1024 * 1024;

/// The account's home: the real OS home when the account is bound to a Linux
/// user, else the virtual `~/.shiny/home/<id>` (the same rule as Files).
pub fn home_for(user_id: &str, os_home: Option<&str>) -> PathBuf {
    match os_home.map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => PathBuf::from(h),
        None => {
            let base = std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| PathBuf::from("."));
            base.join(".shiny")
                .join("home")
                .join(lite_compat::util::sanitize_user(user_id))
        }
    }
}

/// The canonical home, created first when it is the virtual one.
pub fn ensure_home(user_id: &str, os_home: Option<&str>) -> Result<PathBuf, AppError> {
    let home = home_for(user_id, os_home);
    if os_home.map(str::trim).filter(|h| !h.is_empty()).is_none() {
        std::fs::create_dir_all(&home)?;
    }
    std::fs::canonicalize(&home)
        
        .map_err(|_| AppError::Internal("the home folder is unavailable".into()))
}

/// Validate a user path and return it relative to `home`.
pub fn clean_rel(home: &Path, raw: &str) -> Result<PathBuf, AppError> {
    if raw.contains('\0') {
        return Err(AppError::BadRequest("invalid path".into()));
    }
    let mut raw = raw.trim();
    if raw == "~" {
        raw = "";
    }
    let raw = raw.strip_prefix("~/").unwrap_or(raw);
    let raw = raw.strip_prefix("./").unwrap_or(raw);
    let p = Path::new(raw);
    let rel: &Path = if p.is_absolute() {
        p.strip_prefix(home)
            .map_err(|_| AppError::BadRequest("the path must be inside the home folder".into()))?
    } else {
        p
    };
    let mut out = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            Component::ParentDir => return Err(AppError::BadRequest("'..' is not allowed in a path".into())),
            Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::BadRequest("the path must be inside the home folder".into()))
            }
        }
    }
    Ok(out)
}

/// Resolve `raw` inside the (canonical) `home`, refusing anything that escapes
/// it. A path that does not exist yet is checked through its nearest existing
/// ancestor.
pub fn resolve(home: &Path, raw: &str) -> Result<PathBuf, AppError> {
    let rel = clean_rel(home, raw)?;
    if rel.as_os_str().is_empty() {
        return Err(AppError::BadRequest("a file path is required".into()));
    }
    let target = home.join(&rel);
    if let Ok(canon) = std::fs::canonicalize(&target) {
        if !canon.starts_with(home) {
            return Err(AppError::BadRequest("the path escapes the home folder".into()));
        }
        return Ok(canon);
    }
    let mut ancestor = target.parent().map(Path::to_path_buf).unwrap_or_else(|| home.to_path_buf());
    loop {
        if std::fs::symlink_metadata(&ancestor).is_ok() {
            break;
        }
        match ancestor.parent() {
            Some(p) => ancestor = p.to_path_buf(),
            None => break,
        }
    }
    let canon_ancestor = std::fs::canonicalize(&ancestor)
        
        .map_err(|_| AppError::BadRequest("invalid path".into()))?;
    if !canon_ancestor.starts_with(home) {
        return Err(AppError::BadRequest("the path escapes the home folder".into()));
    }
    Ok(target)
}

/// Home-relative display form with `/` separators.
pub fn rel_display(home: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(home).unwrap_or(path);
    let mut out = String::new();
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            if !out.is_empty() {
                out.push('/');
            }
            out.push_str(&seg.to_string_lossy());
        }
    }
    out
}

/// Modification time in milliseconds since the epoch (0 when unknown).
pub fn mtime_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Line ending style of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eol {
    Lf,
    Crlf,
}

impl Eol {
    pub fn as_str(self) -> &'static str {
        match self {
            Eol::Lf => "lf",
            Eol::Crlf => "crlf",
        }
    }
    pub fn parse(s: &str) -> Eol {
        if s.eq_ignore_ascii_case("crlf") { Eol::Crlf } else { Eol::Lf }
    }
}

/// Text encoding of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    /// Not valid UTF-8: read byte for byte as ISO-8859-1 and written back the
    /// same way while every character fits.
    Latin1,
}

impl Encoding {
    pub fn as_str(self) -> &'static str {
        match self {
            Encoding::Utf8 => "utf-8",
            Encoding::Utf8Bom => "utf-8-bom",
            Encoding::Latin1 => "latin1",
        }
    }
    pub fn parse(s: &str) -> Encoding {
        match s.to_ascii_lowercase().as_str() {
            "utf-8-bom" | "utf8-bom" => Encoding::Utf8Bom,
            "latin1" | "iso-8859-1" => Encoding::Latin1,
            _ => Encoding::Utf8,
        }
    }
}

/// A decoded text file: content always uses `\n`.
#[derive(Debug, Clone)]
pub struct Decoded {
    pub content: String,
    pub eol: Eol,
    pub encoding: Encoding,
}

/// Decode file bytes as text, or explain why it is not a text file.
pub fn decode(bytes: &[u8]) -> Result<Decoded, AppError> {
    decode_vec(bytes.to_vec())
}

/// [`decode`] taking the bytes: a UTF-8 file becomes its text without a copy.
pub fn decode_vec(bytes: Vec<u8>) -> Result<Decoded, AppError> {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return Err(AppError::BadRequest("UTF-16 files are not supported by the editor".into()));
    }
    let head = &bytes[..bytes.len().min(8192)];
    if head.contains(&0) {
        return Err(AppError::BadRequest("this is a binary file, not text".into()));
    }
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        (String::from_utf8_lossy(rest).into_owned(), Encoding::Utf8Bom)
    } else {
        match String::from_utf8(bytes) {
            Ok(s) => (s, Encoding::Utf8),
            Err(e) => (e.into_bytes().iter().map(|&b| b as char).collect(), Encoding::Latin1),
        }
    };
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count().saturating_sub(crlf);
    let eol = if crlf > 0 && crlf >= lf { Eol::Crlf } else { Eol::Lf };
    let content = if text.contains('\r') { text.replace("\r\n", "\n") } else { text };
    Ok(Decoded { content, eol, encoding })
}

/// Encode `content` (any line endings) back to bytes. Returns the encoding
/// actually used: a Latin-1 file that gained a character outside it is saved
/// as UTF-8.
pub fn encode(content: &str, eol: Eol, encoding: Encoding) -> (Vec<u8>, Encoding) {
    let normalized;
    let mut text: &str = content;
    if text.contains('\r') {
        normalized = text.replace("\r\n", "\n");
        text = &normalized;
    }
    let with_eol;
    if eol == Eol::Crlf {
        with_eol = text.replace('\n', "\r\n");
        text = &with_eol;
    }
    match encoding {
        Encoding::Latin1 if text.chars().all(|c| (c as u32) < 256) => {
            (text.chars().map(|c| c as u32 as u8).collect(), Encoding::Latin1)
        }
        Encoding::Utf8Bom => {
            let mut out = vec![0xEF, 0xBB, 0xBF];
            out.extend_from_slice(text.as_bytes());
            (out, Encoding::Utf8Bom)
        }
        _ => (text.as_bytes().to_vec(), Encoding::Utf8),
    }
}

/// A text file read from disk.
#[derive(Debug, Clone)]
pub struct TextFile {
    pub decoded: Decoded,
    pub mtime: i64,
    pub size: u64,
}

/// Read a text file, enforcing the size cap and refusing folders and binaries.
pub fn read_text(path: &Path) -> Result<TextFile, AppError> {
    let meta = std::fs::metadata(path)
        
        .map_err(|_| AppError::NotFound("no such file".into()))?;
    if meta.is_dir() {
        return Err(AppError::BadRequest("that is a folder, not a file".into()));
    }
    if meta.len() > MAX_OPEN_BYTES {
        return Err(AppError::BadRequest(format!(
            "the file is too large to edit ({} MB, the limit is {} MB)",
            meta.len() / (1024 * 1024),
            MAX_OPEN_BYTES / (1024 * 1024)
        )));
    }
    let bytes = std::fs::read(path)?;
    let decoded = decode_vec(bytes)?;
    Ok(TextFile { decoded, mtime: mtime_ms(&meta), size: meta.len() })
}

/// What a write produced.
#[derive(Debug, Clone)]
pub struct Written {
    pub mtime: i64,
    pub size: u64,
    pub encoding: Encoding,
    pub created: bool,
}

/// Write `bytes` atomically: a temporary file next to the target, the target's
/// permissions copied over, then a rename.
pub fn write_atomic(path: &Path, bytes: &[u8], create_dirs: bool) -> Result<(bool, std::fs::Metadata), AppError> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::BadRequest("invalid path".into()))?;
    if create_dirs {
        std::fs::create_dir_all(parent)?;
    } else if std::fs::metadata(parent).map(|m| !m.is_dir()).unwrap_or(true) {
        return Err(AppError::NotFound("the folder does not exist".into()));
    }
    let existing = std::fs::metadata(path).ok();
    if existing.as_ref().is_some_and(|m| m.is_dir()) {
        return Err(AppError::BadRequest("that is a folder, not a file".into()));
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".{name}.editor-{}-{nanos}.tmp", std::process::id()));
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    if let Some(meta) = &existing {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    let meta = std::fs::metadata(path)?;
    Ok((existing.is_none(), meta))
}

/// Encode and write a text file.
pub fn write_text(
    path: &Path,
    content: &str,
    eol: Eol,
    encoding: Encoding,
    create_dirs: bool,
) -> Result<Written, AppError> {
    let (bytes, used) = encode(content, eol, encoding);
    let (created, meta) = write_atomic(path, &bytes, create_dirs)?;
    Ok(Written { mtime: mtime_ms(&meta), size: meta.len(), encoding: used, created })
}

/// Line ending a brand-new file gets.
pub fn default_eol() -> Eol {
    Eol::Lf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf8_crlf_and_bom() {
        let d = decode(b"a\r\nb\r\n").unwrap();
        assert_eq!(d.content, "a\nb\n");
        assert_eq!(d.eol, Eol::Crlf);
        assert_eq!(d.encoding, Encoding::Utf8);

        let d = decode(b"\xEF\xBB\xBFhi\n").unwrap();
        assert_eq!(d.content, "hi\n");
        assert_eq!(d.encoding, Encoding::Utf8Bom);
    }

    #[test]
    fn latin1_round_trips() {
        let d = decode(b"caf\xe9\n").unwrap();
        assert_eq!(d.encoding, Encoding::Latin1);
        assert_eq!(d.content, "caf\u{e9}\n");
        let (bytes, enc) = encode(&d.content, d.eol, d.encoding);
        assert_eq!(bytes, b"caf\xe9\n");
        assert_eq!(enc, Encoding::Latin1);
        // A character outside Latin-1 falls back to UTF-8.
        let (bytes, enc) = encode("\u{20ac}", Eol::Lf, Encoding::Latin1);
        assert_eq!(enc, Encoding::Utf8);
        assert_eq!(bytes, "\u{20ac}".as_bytes());
    }

    #[test]
    fn refuses_binary() {
        assert!(decode(b"\x7fELF\0\0\0").is_err());
        assert!(decode(b"\xFF\xFEa\0").is_err());
    }

    #[test]
    fn encodes_crlf() {
        let (bytes, _) = encode("a\nb", Eol::Crlf, Encoding::Utf8);
        assert_eq!(bytes, b"a\r\nb");
        let (bytes, _) = encode("a\r\nb", Eol::Lf, Encoding::Utf8);
        assert_eq!(bytes, b"a\nb");
    }

    #[test]
    fn clean_rel_rules() {
        let home = Path::new("/home/u");
        assert_eq!(clean_rel(home, "Documents/a.txt").unwrap(), PathBuf::from("Documents/a.txt"));
        assert_eq!(clean_rel(home, "~/a.txt").unwrap(), PathBuf::from("a.txt"));
        assert_eq!(clean_rel(home, "/home/u/x/y.rs").unwrap(), PathBuf::from("x/y.rs"));
        assert!(clean_rel(home, "../etc/passwd").is_err());
        assert!(clean_rel(home, "/etc/passwd").is_err());
        assert!(clean_rel(home, "a/../../b").is_err());
    }

    #[test]
    fn resolve_stays_in_home() {
        let base = std::env::temp_dir().join(format!("editor-home-{}", std::process::id()));
        let home = base.join("home");
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        std::fs::write(base.join("secret.txt"), b"x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("secret.txt"), home.join("link.txt")).ok();
        let home = std::fs::canonicalize(&home).unwrap();

        assert!(resolve(&home, "Documents/new.txt").is_ok());
        assert!(resolve(&home, "Documents/sub/new.txt").is_ok());
        #[cfg(unix)]
        assert!(resolve(&home, "link.txt").is_err());

        let target = resolve(&home, "Documents/w.txt").unwrap();
        let w = write_text(&target, "one\ntwo\n", Eol::Crlf, Encoding::Utf8, false).unwrap();
        assert!(w.created);
        assert_eq!(std::fs::read(&target).unwrap(), b"one\r\ntwo\r\n");
        let back = read_text(&target).unwrap();
        assert_eq!(back.decoded.content, "one\ntwo\n");
        assert_eq!(back.decoded.eol, Eol::Crlf);
        let w = write_text(&target, "three\n", Eol::Lf, Encoding::Utf8, false).unwrap();
        assert!(!w.created);
        // No temporary files left behind.
        let leftovers: Vec<_> = std::fs::read_dir(home.join("Documents")).unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }
}
