//! The system's fonts, for the characters Roboto and DejaVu lack (Chinese,
//! Japanese, Korean and many others). Nothing here runs until a text needs it:
//! then the font folders are listed once, and files are looked into until one
//! has the character. No fontconfig: a file is judged by what it holds.

use std::cell::{OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::text::{Face, FxMap};

/// Maps a font file for the life of the process.
pub(crate) fn map(path: &Path) -> Option<&'static [u8]> {
    let map = open(path)?;
    let map: &'static memmap2::Mmap = Box::leak(Box::new(map));
    Some(&map[..])
}

fn open(path: &Path) -> Option<memmap2::Mmap> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: font files are replaced by renaming (package updates), never
    // rewritten in place, so the mapping stays valid.
    unsafe { memmap2::Mmap::map(&file) }.ok()
}

/// Every font file of the system and of the user, the likeliest first.
pub(crate) fn files() -> &'static [PathBuf] {
    static FILES: OnceLock<Vec<PathBuf>> = OnceLock::new();
    FILES.get_or_init(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut dirs: Vec<PathBuf> = std::env::var_os("LITE_UI_FONT_DIR").map(PathBuf::from).into_iter().collect();
        if let Some(h) = &home {
            dirs.push(h.join(".local/share/fonts"));
            dirs.push(h.join(".fonts"));
        }
        dirs.push("/usr/local/share/fonts".into());
        dirs.push("/usr/share/fonts".into());
        let mut out = Vec::new();
        for d in dirs {
            list(&d, 0, &mut out);
        }
        out.sort_by_cached_key(|p| rank(&p.file_name().unwrap_or_default().to_string_lossy()));
        out.dedup();
        out
    })
}

fn list(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth < 5 {
                list(&p, depth + 1, out);
            }
        } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| ["ttf", "otf", "ttc", "otc"].contains(&x.to_ascii_lowercase().as_str())) {
            out.push(p);
        }
    }
}

/// How well a file suits running text, lowest first: plain sans faces, then
/// serifs, then anything bold, slanted, thin or of fixed width.
fn rank(name: &str) -> u32 {
    let n = name.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    let mut r = 0;
    if has(&["bold", "black", "heavy", "italic", "oblique", "light", "thin", "medium", "condensed"]) {
        r += 8;
    }
    if has(&["mono", "typewriter", "symbols2", "display"]) {
        r += 4;
    }
    if has(&["serif", "ming", "mincho", "song", "batang", "myungjo", "naskh", "kufi"]) {
        r += 2;
    }
    // Pictures come from `emoji`, and last-resort faces only draw boxes.
    if has(&["emoji", "lastresort", "colrv1"]) {
        r += 100;
    }
    if has(&["cjk", "sourcehan"]) {
        // One file for Chinese, Japanese and Korean, with the shapes of each.
        return r;
    }
    r + 1
}

/// The face inside a collection of all three East Asian scripts that has the
/// shapes the user reads: Japanese, Korean, simplified, Taiwan, Hong Kong.
fn cjk_index(language: &str) -> u32 {
    let l = language.to_ascii_lowercase();
    match l.get(..2) {
        Some("ko") => 1,
        Some("zh") if ["hk", "mo"].iter().any(|r| l[2..].contains(r)) => 4,
        Some("zh") if ["tw", "hant"].iter().any(|r| l[2..].contains(r)) => 3,
        Some("zh") => 2,
        _ => 0,
    }
}

/// The user's locale (`ja_JP.UTF-8`), whether or not Lite speaks that language.
fn locale() -> String {
    ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).unwrap_or_default()
}

/// The faces opened so far and what is known not to exist.
#[derive(Default)]
pub(crate) struct Chain {
    open: RefCell<Vec<(PathBuf, &'static Face)>>,
    /// Characters looked for in vain, by group of 128: after a few, the whole
    /// group is given up, so a text in a script no font has stays cheap.
    missing: RefCell<FxMap<u32, u8>>,
    language: OnceCell<u32>,
}

impl Chain {
    /// The first font of the system that has `c`.
    pub fn find(&self, c: char) -> Option<&'static Face> {
        if let Some(f) = self.open.borrow().iter().find(|f| f.1.has(c)) {
            return Some(f.1);
        }
        let group = c as u32 >> 7;
        if self.missing.borrow().get(&group).is_some_and(|n| *n >= 4) {
            return None;
        }
        for p in files() {
            if self.open.borrow().iter().any(|f| f.0 == *p) {
                continue;
            }
            // Looked into, and let go unless it is the one.
            let Some(m) = open(p) else { continue };
            let index = self.index(p, &m);
            if !Face::holds(&m, index, c) {
                continue;
            }
            let m: &'static memmap2::Mmap = Box::leak(Box::new(m));
            if let Some(f) = Face::from_data(m, index) {
                let f: &'static Face = Box::leak(Box::new(f));
                self.open.borrow_mut().push((p.clone(), f));
                return Some(f);
            }
        }
        *self.missing.borrow_mut().entry(group).or_insert(0) += 1;
        None
    }

    fn index(&self, p: &Path, data: &[u8]) -> u32 {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        // "ttcf", then a version, then how many faces.
        let faces = if data.starts_with(b"ttcf") && data.len() > 12 { u32::from_be_bytes([data[8], data[9], data[10], data[11]]) } else { 1 };
        if faces < 4 || !(name.contains("CJK") || name.contains("SourceHan")) {
            return 0;
        }
        (*self.language.get_or_init(|| cjk_index(&locale()))).min(faces - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_faces_come_first() {
        let mut v = vec!["NotoSerifCJK-Regular.ttc", "NotoSansCJK-Bold.ttc", "NotoColorEmoji.ttf", "NotoSansThai-Regular.ttf", "NotoSansCJK-Regular.ttc"];
        v.sort_by_key(|n| rank(n));
        assert_eq!(v, ["NotoSansCJK-Regular.ttc", "NotoSansThai-Regular.ttf", "NotoSerifCJK-Regular.ttc", "NotoSansCJK-Bold.ttc", "NotoColorEmoji.ttf"]);
    }

    #[test]
    fn east_asian_shapes_follow_the_language() {
        assert_eq!(["ja", "ko", "zh", "zh-TW", "zh_HK", "it", ""].map(cjk_index), [0, 1, 2, 3, 4, 0, 0]);
    }

    #[test]
    fn a_character_nobody_has_is_given_up() {
        let c = Chain::default();
        // Private use, plane 16.
        for i in 0..8 {
            assert!(c.find(char::from_u32(0x10_ff00 + i).unwrap()).is_none());
        }
        assert_eq!(c.missing.borrow().values().copied().max(), Some(4));
    }
}
