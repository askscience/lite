//! What type a file is, by the names `shared-mime-info` uses: a folder, the
//! extension (a table for the common ones, the system's `globs2` for the
//! rest), and for a file whose name says nothing its first bytes.
//!
//! One type often has several names (`audio/flac`, `audio/x-flac`), and is a
//! kind of another (a Rust source is plain text): [`names`] and [`parents`],
//! from a small table and the system's `aliases` and `subclasses`. The system's
//! files are read once, the first time something is not in the tables.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

pub const FOLDER: &str = "inode/directory";
pub const UNKNOWN: &str = "application/octet-stream";

/// The types of the extensions met every day.
#[rustfmt::skip]
const EXTENSIONS: &[(&str, &str)] = &[
    ("image/png", "png"), ("image/jpeg", "jpg jpeg jpe"), ("image/gif", "gif"), ("image/webp", "webp"),
    ("image/bmp", "bmp"), ("image/svg+xml", "svg"), ("image/avif", "avif"), ("image/heif", "heic heif"),
    ("image/vnd.microsoft.icon", "ico"), ("image/tiff", "tif tiff"), ("image/jxl", "jxl"),
    ("video/mp4", "mp4 m4v"), ("video/webm", "webm"), ("video/x-matroska", "mkv"), ("video/quicktime", "mov qt"),
    ("video/ogg", "ogv"), ("video/x-msvideo", "avi"), ("video/x-ms-wmv", "wmv"), ("video/x-flv", "flv"),
    ("video/mpeg", "mpg mpeg"), ("video/mp2t", "m2ts mts"), ("video/3gpp", "3gp"),
    ("audio/mpeg", "mp3"), ("audio/x-wav", "wav"), ("audio/ogg", "ogg oga"), ("audio/x-opus+ogg", "opus"),
    ("audio/flac", "flac"), ("audio/mp4", "m4a"), ("audio/aac", "aac"), ("audio/x-aiff", "aif aiff"),
    ("audio/x-ms-wma", "wma"), ("audio/midi", "mid midi"), ("audio/x-mpegurl", "m3u m3u8"),
    ("application/pdf", "pdf"), ("application/epub+zip", "epub"), ("application/vnd.comicbook+zip", "cbz"),
    ("application/vnd.oasis.opendocument.text", "odt"), ("application/vnd.oasis.opendocument.text-template", "ott"),
    ("application/vnd.oasis.opendocument.spreadsheet", "ods"), ("application/vnd.oasis.opendocument.presentation", "odp"),
    ("application/vnd.openxmlformats-officedocument.wordprocessingml.document", "docx"),
    ("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "xlsx"),
    ("application/vnd.openxmlformats-officedocument.presentationml.presentation", "pptx"),
    ("application/vnd.ms-excel.sheet.macroEnabled.12", "xlsm"),
    ("application/msword", "doc"), ("application/vnd.ms-excel", "xls"), ("application/vnd.ms-powerpoint", "ppt"),
    ("application/rtf", "rtf"),
    ("text/plain", "txt text log conf cfg"), ("text/markdown", "md markdown mkd"), ("text/x-rst", "rst"),
    ("application/json", "json"), ("application/xml", "xml"), ("text/csv", "csv"), ("text/tab-separated-values", "tsv"),
    ("text/html", "html htm"), ("application/xhtml+xml", "xhtml"), ("text/css", "css"),
    ("text/javascript", "js mjs cjs jsx"), ("application/typescript", "ts tsx"),
    ("text/rust", "rs"), ("text/x-python", "py"), ("application/x-shellscript", "sh bash zsh"),
    ("application/toml", "toml"), ("application/yaml", "yaml yml"), ("text/x-ini", "ini"), ("application/sql", "sql"),
    ("text/x-csrc", "c"), ("text/x-chdr", "h"), ("text/x-c++src", "cpp cc cxx"), ("text/x-c++hdr", "hpp hh hxx"),
    ("text/x-java", "java"), ("text/x-go", "go"), ("text/x-patch", "patch diff"), ("text/x-kotlin", "kt"),
    ("text/x-lua", "lua"), ("application/x-ruby", "rb"), ("application/x-php", "php"), ("application/x-perl", "pl pm"),
    ("text/vcard", "vcf vcard"), ("text/calendar", "ics"), ("message/rfc822", "eml"), ("application/x-desktop", "desktop"),
    ("application/zip", "zip"), ("application/gzip", "gz"), ("application/x-compressed-tar", "tgz tar.gz"),
    ("application/x-tar", "tar"), ("application/x-xz-compressed-tar", "txz tar.xz"), ("application/x-bzip2-compressed-tar", "tbz2 tar.bz2"),
    ("application/x-zstd-compressed-tar", "tzst tar.zst"), ("application/x-7z-compressed", "7z"), ("application/vnd.rar", "rar"),
    ("application/vnd.debian.binary-package", "deb"), ("application/x-rpm", "rpm"), ("application/vnd.efi.iso", "iso"),
    ("application/vnd.appimage", "appimage"), ("application/vnd.flatpak.ref", "flatpakref"), ("application/x-bittorrent", "torrent"),
    ("font/ttf", "ttf"), ("font/otf", "otf"), ("font/collection", "ttc"), ("font/woff", "woff"), ("font/woff2", "woff2"),
];

/// Names of the same type, the one Lite uses first.
const SAME: &[&[&str]] = &[
    &["audio/flac", "audio/x-flac"],
    &["audio/x-wav", "audio/wav", "audio/vnd.wave"],
    &["audio/mpeg", "audio/mp3", "audio/x-mp3"],
    &["audio/mp4", "audio/x-m4a", "audio/m4a"],
    &["audio/ogg", "audio/x-vorbis+ogg", "audio/vorbis", "application/ogg"],
    &["audio/x-opus+ogg", "audio/opus"],
    &["audio/x-aiff", "audio/aiff"],
    &["video/x-matroska", "video/matroska"],
    &["video/x-msvideo", "video/avi", "video/vnd.avi", "video/msvideo"],
    &["video/mp4", "video/x-m4v"],
    &["image/vnd.microsoft.icon", "image/x-icon", "image/x-ico"],
    &["image/heif", "image/heic"],
    &["image/bmp", "image/x-bmp", "image/x-ms-bmp"],
    &["application/pdf", "application/x-pdf"],
    &["text/markdown", "text/x-markdown"],
    &["application/x-shellscript", "text/x-sh", "text/x-shellscript", "application/x-sh"],
    &["text/rust", "text/x-rust"],
    &["text/x-python", "text/x-python3", "text/x-script.python"],
    &["application/yaml", "application/x-yaml", "text/yaml", "text/x-yaml"],
    &["application/toml", "text/x-toml"],
    &["application/sql", "text/x-sql"],
    &["text/javascript", "application/javascript", "application/x-javascript"],
    &["application/typescript", "text/x-typescript"],
    &["application/xml", "text/xml"],
    &["text/x-patch", "text/x-diff"],
    &["application/rtf", "text/rtf"],
    &["application/zip", "application/x-zip-compressed", "application/x-zip"],
    &["application/gzip", "application/x-gzip"],
    &["application/vnd.rar", "application/x-rar", "application/x-rar-compressed"],
    &["application/vnd.comicbook+zip", "application/x-cbz"],
    &["application/vnd.efi.iso", "application/x-cd-image", "application/x-iso9660-image"],
    &["text/vcard", "text/x-vcard", "text/directory"],
    &["font/ttf", "application/x-font-ttf"],
    &["font/otf", "application/x-font-otf"],
];

/// Types that are plain text though their name does not say so.
const TEXTS: &[&str] = &[
    "application/json", "application/xml", "application/x-shellscript", "application/yaml", "application/toml", "application/sql",
    "application/typescript", "application/x-ruby", "application/x-php", "application/x-perl", "application/x-desktop", "application/x-ndjson",
];

/// What the system knows (`/usr/share/mime`): nothing where it is not installed.
#[derive(Default)]
struct System {
    /// Extension (or `tar.gz`) to type, lower case.
    globs: HashMap<String, String>,
    /// Another name to the type's own.
    alias: HashMap<String, String>,
    parent: HashMap<String, Vec<String>>,
}

fn system() -> &'static System {
    static S: OnceLock<System> = OnceLock::new();
    S.get_or_init(|| {
        let mut s = System::default();
        for dir in crate::open::data_dirs() {
            let read = |f: &str| std::fs::read_to_string(dir.join("mime").join(f)).unwrap_or_default();
            s.read(&read("globs2"), &read("aliases"), &read("subclasses"));
        }
        s
    })
}

impl System {
    /// Adds a database's files; what is there already stays (the user's comes first).
    fn read(&mut self, globs: &str, aliases: &str, subclasses: &str) {
        // `80:text/html:*.html`, the heaviest first in the file.
        for l in globs.lines().filter(|l| !l.starts_with('#')) {
            let mut p = l.splitn(4, ':').skip(1);
            let (Some(mime), Some(glob)) = (p.next(), p.next()) else { continue };
            if let Some(ext) = glob.strip_prefix("*.").filter(|e| !e.contains(['*', '?', '['])) {
                self.globs.entry(ext.to_ascii_lowercase()).or_insert_with(|| mime.to_string());
            }
        }
        for l in aliases.lines() {
            if let Some((a, b)) = l.split_once(' ') {
                self.alias.entry(a.to_string()).or_insert_with(|| b.trim().to_string());
            }
        }
        for l in subclasses.lines() {
            if let Some((a, b)) = l.split_once(' ') {
                self.parent.entry(a.to_string()).or_default().push(b.trim().to_string());
            }
        }
    }
}

fn table(ext: &str) -> Option<&'static str> {
    EXTENSIONS.iter().find(|(_, list)| list.split(' ').any(|e| e == ext)).map(|(m, _)| *m)
}

/// The type a file name says, `None` when it says nothing.
pub fn by_name(name: &str) -> Option<&'static str> {
    let name = name.to_ascii_lowercase();
    // `photo.tar.gz` before `gz`; a dot file's own name is no extension.
    let mut parts = name.trim_start_matches('.').splitn(2, '.');
    parts.next();
    let mut rest = parts.next()?;
    let exts = {
        let mut v = vec![rest];
        while let Some((_, r)) = rest.split_once('.') {
            v.push(r);
            rest = r;
        }
        v
    };
    exts.iter().find_map(|e| table(e)).or_else(|| exts.iter().find_map(|e| system().globs.get(*e).map(String::as_str)))
}

/// The type of the file at `path`.
pub fn of(path: &Path) -> String {
    if path.is_dir() {
        return FOLDER.into();
    }
    let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    if let Some(m) = by_name(&name) {
        return m.to_string();
    }
    let mut head = [0u8; 512];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).unwrap_or(0);
    sniff(&head[..n]).into()
}

/// The type of a file with no name to go by, from its first bytes.
fn sniff(b: &[u8]) -> &'static str {
    const MAGIC: &[(&[u8], &str)] = &[
        (b"\x89PNG", "image/png"),
        (b"\xff\xd8\xff", "image/jpeg"),
        (b"GIF8", "image/gif"),
        (b"%PDF-", "application/pdf"),
        (b"PK\x03\x04", "application/zip"),
        (b"\x1f\x8b", "application/gzip"),
        (b"ID3", "audio/mpeg"),
        (b"fLaC", "audio/flac"),
        (b"OggS", "audio/ogg"),
        (b"\x1aE\xdf\xa3", "video/x-matroska"),
        (b"\x7fELF", "application/x-executable"),
        (b"#!", "application/x-shellscript"),
        (b"<?xml", "application/xml"),
    ];
    if let Some((_, m)) = MAGIC.iter().find(|(m, _)| b.starts_with(m)) {
        return m;
    }
    if b.get(4..8) == Some(b"ftyp") {
        return "video/mp4";
    }
    // The last character may be cut in half.
    let text = match std::str::from_utf8(b) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none(),
    };
    if !b.is_empty() && text && !b.contains(&0) {
        "text/plain"
    } else {
        UNKNOWN
    }
}

/// The names of `mime`, itself first.
pub fn names(mime: &str) -> Vec<String> {
    let mut out = vec![mime.to_string()];
    let mut add = |m: &str| {
        if !out.iter().any(|x| x == m) {
            out.push(m.to_string());
        }
    };
    let known = SAME.iter().find(|g| g.contains(&mime));
    known.into_iter().flat_map(|g| g.iter()).for_each(|m| add(m));
    // Links have no other names: the system's files stay unread for them.
    if known.is_none() && !mime.starts_with("x-scheme-handler/") && !mime.starts_with("inode/") {
        let s = system();
        let own = s.alias.get(mime).map_or(mime, String::as_str);
        add(own);
        s.alias.iter().filter(|(_, b)| *b == own).for_each(|(a, _)| add(a));
    }
    out
}

/// The types `mime` is a kind of, the nearest first.
pub fn parents(mime: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if mime.starts_with("x-scheme-handler/") || mime.starts_with("inode/") || mime == "text/plain" || mime == UNKNOWN {
        return out;
    }
    let s = system();
    let mut todo = names(mime);
    while let Some(m) = todo.pop() {
        for p in s.parent.get(&m).into_iter().flatten() {
            if p != UNKNOWN && p != mime && !out.contains(p) {
                out.push(p.clone());
                todo.push(p.clone());
            }
        }
    }
    let text = names(mime).iter().any(|m| m.starts_with("text/") || TEXTS.contains(&m.as_str()));
    if text && !out.iter().any(|m| m == "text/plain") {
        out.push("text/plain".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_by_name() {
        assert_eq!(by_name("Film.MKV"), Some("video/x-matroska"));
        assert_eq!(by_name("a.b.tar.gz"), Some("application/x-compressed-tar"));
        assert_eq!(by_name("notes.2026.md"), Some("text/markdown"));
        assert_eq!(by_name("README"), None);
        assert_eq!(by_name(".bashrc"), None);
    }

    #[test]
    fn no_extension_twice_in_the_table() {
        let mut seen = std::collections::HashSet::new();
        for (_, list) in EXTENSIONS {
            for e in list.split(' ') {
                assert!(seen.insert(e), "{e}");
            }
        }
    }

    #[test]
    fn a_file_without_a_name_to_go_by() {
        assert_eq!(sniff(b"hello\n"), "text/plain");
        assert_eq!(sniff("perch\u{e9}".as_bytes().split_last().unwrap().1), "text/plain");
        assert_eq!(sniff(b"\x89PNG\r\n"), "image/png");
        assert_eq!(sniff(b"a\0b"), UNKNOWN);
        assert_eq!(sniff(b""), UNKNOWN);
        assert_eq!(of(Path::new("/")), FOLDER);
    }

    #[test]
    fn names_and_parents() {
        assert!(names("audio/x-flac").contains(&"audio/flac".to_string()));
        assert_eq!(names("x-scheme-handler/https"), ["x-scheme-handler/https"]);
        assert!(parents("text/rust").contains(&"text/plain".to_string()));
        assert!(parents("application/json").contains(&"text/plain".to_string()));
        assert!(!parents("image/png").contains(&"text/plain".to_string()));
        let mut s = System::default();
        s.read("#c\n80:model/x-blend:*.blend\n50:text/x:readme*\n", "a/old a/new\n", "a/new a/base\n");
        assert_eq!(s.globs.get("blend").map(String::as_str), Some("model/x-blend"));
        assert_eq!((s.globs.len(), s.alias["a/old"].as_str(), s.parent["a/new"][0].as_str()), (1, "a/new", "a/base"));
    }
}
