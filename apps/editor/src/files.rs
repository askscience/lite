//! Paths and file I/O for the window. A tab names its file as the assistant
//! and the database do: home-relative ("Documents/a.md") when it is inside the
//! home, absolute otherwise (the window opens any file the user picks; the
//! MCP tools stay inside the home).

use std::path::{Path, PathBuf};

use lite_editor_core::fsx::{self, Encoding, Eol, TextFile};

/// The user's home, canonical.
pub fn home() -> PathBuf {
    let h = std::env::var_os("HOME").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| PathBuf::from("/"));
    std::fs::canonicalize(&h).unwrap_or(h)
}

/// The name a tab keeps for `abs`: home-relative inside the home.
pub fn display_of(home: &Path, abs: &Path) -> String {
    let canon = std::fs::canonicalize(abs).unwrap_or_else(|_| abs.to_path_buf());
    if canon.starts_with(home) && canon != home {
        fsx::rel_display(home, &canon)
    } else {
        canon.to_string_lossy().into_owned()
    }
}

/// The file a tab's name stands for.
pub fn abs_of(home: &Path, display: &str) -> PathBuf {
    let p = Path::new(display);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        home.join(display.strip_prefix("~/").unwrap_or(display))
    }
}

/// A command-line or message argument (absolute, `~/`, home-relative or
/// relative to `cwd`) as a tab's name.
pub fn arg_to_display(home: &Path, cwd: Option<&Path>, arg: &str) -> String {
    let arg = arg.trim();
    let abs = if let Some(rest) = arg.strip_prefix("~/") {
        home.join(rest)
    } else if let Some(rest) = arg.strip_prefix("file://") {
        PathBuf::from(percent_decode(rest))
    } else if Path::new(arg).is_absolute() {
        PathBuf::from(arg)
    } else if let Some(c) = cwd.filter(|c| c.join(arg).exists()) {
        c.join(arg)
    } else {
        home.join(arg)
    };
    display_of(home, &abs)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The last part of a tab's name.
pub fn base_name(display: &str) -> &str {
    display.rsplit('/').next().unwrap_or(display)
}

/// The folder part of a tab's name ("" for a file in the home).
pub fn folder_of(display: &str) -> &str {
    display.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Reads a text file; the error as the user sees it.
/// A change time for the file chooser's date column.
pub fn date_label(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()).unwrap_or_default()
}

pub fn read(abs: &Path) -> Result<TextFile, String> {
    fsx::read_text(abs).map_err(|e| e.to_string())
}

/// The modification time of `abs` (None: gone).
pub fn mtime(abs: &Path) -> Option<i64> {
    std::fs::metadata(abs).ok().filter(|m| m.is_file()).map(|m| fsx::mtime_ms(&m))
}

/// Writes `content` keeping the line endings and the encoding; the new mtime
/// and the encoding used (a Latin-1 file that gained other characters becomes UTF-8).
pub fn write(abs: &Path, content: &str, eol: Eol, enc: Encoding) -> Result<(i64, Encoding), String> {
    fsx::write_text(abs, content, eol, enc, false).map(|w| (w.mtime, w.encoding)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let base = std::env::temp_dir().join(format!("lite-editor-files-{}", std::process::id()));
        let home = base.join("home");
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        let home = std::fs::canonicalize(&home).unwrap();
        std::fs::write(home.join("Documents/a.md"), "x").unwrap();
        assert_eq!(display_of(&home, &home.join("Documents/a.md")), "Documents/a.md");
        assert_eq!(arg_to_display(&home, None, "~/Documents/a.md"), "Documents/a.md");
        assert_eq!(arg_to_display(&home, Some(&home.join("Documents")), "a.md"), "Documents/a.md");
        assert_eq!(arg_to_display(&home, None, "/etc/hostname"), "/etc/hostname");
        let enc = format!("file://{}/Documents/a%2Emd", home.display());
        assert_eq!(arg_to_display(&home, None, &enc), "Documents/a.md");
        assert_eq!(abs_of(&home, "Documents/a.md"), home.join("Documents/a.md"));
        assert_eq!(abs_of(&home, "/etc/hostname"), PathBuf::from("/etc/hostname"));
        assert_eq!(base_name("Documents/a.md"), "a.md");
        assert_eq!(folder_of("Documents/a.md"), "Documents");
        assert_eq!(folder_of("a.md"), "");
        let _ = std::fs::remove_dir_all(&base);
    }
}
