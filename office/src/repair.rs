//! What can still be read of a damaged package (.docx, .xlsx, .odt...): a download that
//! stopped halfway has lost its list of parts at the end, but each part begins with its
//! own name. The apps open the result as a new document, so the damaged file stays as it is.

use std::collections::BTreeMap;

use flate2::{Decompress, FlushDecompress, Status};

use crate::keep;

const MAX_PART: u64 = 256 << 20;
const MAX_ALL: u64 = 512 << 20;
/// More beginnings than any document has: something made to waste time.
const MAX_TRIES: usize = 20_000;

/// A package rebuilt from parts found in the bytes.
pub struct Repaired {
    pub file: Vec<u8>,
    /// Every part the others name is there: the package can be edited in place.
    /// Otherwise it has to be written anew.
    pub whole: bool,
}

/// Rebuilds the package in `bytes`; `None` when it is none or nothing is left of it.
pub fn package(bytes: &[u8]) -> Option<Repaired> {
    let parts = parts(bytes);
    let main = parts.contains_key("content.xml") || parts.contains_key("[Content_Types].xml");
    if !main {
        return None;
    }
    Some(Repaired { whole: whole(&parts), file: keep::write_package(&parts)? })
}

fn u16_at(b: &[u8], i: usize) -> usize {
    b.get(i..i + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as usize)
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    b.get(i..i + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The parts that unpack to their end, by the name in front of each. Of two with one
/// name the one with the right checksum counts, then the first.
fn parts(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut found: BTreeMap<String, (bool, Vec<u8>)> = BTreeMap::new();
    let (mut at, mut tries, mut left) = (0, 0, MAX_ALL);
    while let Some(n) = bytes.get(at..).and_then(|b| b.windows(4).position(|w| w == b"PK\x03\x04")) {
        let head = at + n;
        at = head + 4;
        tries += 1;
        if tries > MAX_TRIES || left == 0 {
            break;
        }
        let (method, crc, packed) = (u16_at(bytes, head + 8), u32_at(bytes, head + 14), u32_at(bytes, head + 18) as usize);
        let start = head + 30 + u16_at(bytes, head + 26);
        let Some(name) = bytes.get(head + 30..start).and_then(|b| std::str::from_utf8(b).ok()).filter(|n| named(n)) else { continue };
        let Some(data) = bytes.get(start + u16_at(bytes, head + 28)..) else { continue };
        let cap = MAX_PART.min(left);
        let (out, used) = match method {
            0 => match data.get(..packed) {
                Some(d) if packed as u64 <= cap => (d.to_vec(), packed),
                _ => continue,
            },
            8 => {
                let Some(x) = unpack(data, cap as usize) else { continue };
                x
            }
            _ => continue,
        };
        left -= out.len() as u64;
        let mut sum = flate2::Crc::new();
        sum.update(&out);
        // Bit 3: the checksum comes after the data.
        let after = bytes.get(start + u16_at(bytes, head + 28) + used..).unwrap_or_default();
        let crc = match u16_at(bytes, head + 6) & 8 {
            0 => crc,
            _ => u32_at(after, if after.starts_with(b"PK\x07\x08") { 4 } else { 0 }),
        };
        let right = sum.sum() == crc;
        at = start + u16_at(bytes, head + 28) + used;
        match found.get(name) {
            Some((r, _)) if *r || !right => {}
            _ => {
                found.insert(name.to_string(), (right, out));
            }
        }
    }
    found.into_iter().map(|(n, (_, d))| (n, d)).collect()
}

/// What `data` unpacks to and how much of it that took; `None` when its end is missing.
fn unpack(data: &[u8], cap: usize) -> Option<(Vec<u8>, usize)> {
    let mut z = Decompress::new(false);
    let mut out = Vec::with_capacity(64 << 10);
    loop {
        let before = (z.total_in(), z.total_out());
        let rest = data.get(z.total_in() as usize..)?;
        match z.decompress_vec(rest, &mut out, FlushDecompress::None).ok()? {
            Status::StreamEnd => return Some((out, z.total_in() as usize)),
            _ if out.len() >= cap => return None,
            _ if out.len() == out.capacity() => out.reserve(out.len()),
            _ if (z.total_in(), z.total_out()) == before => return None,
            _ => {}
        }
    }
}

fn named(n: &str) -> bool {
    !n.is_empty() && n.len() < 512 && !n.starts_with('/') && !n.ends_with('/') && !n.contains("..") && !n.contains('\\') && !n.chars().any(char::is_control)
}

/// Whether every part that is named by a relationship or by the manifest is there.
fn whole(parts: &BTreeMap<String, Vec<u8>>) -> bool {
    let text = |d: &[u8]| String::from_utf8_lossy(d).into_owned();
    if let Some(m) = parts.get("META-INF/manifest.xml") {
        let m = text(m);
        return m.split("full-path=\"").skip(1).filter_map(|s| s.split('"').next()).all(|p| p.is_empty() || p.ends_with('/') || parts.contains_key(&plain(p)));
    }
    if parts.contains_key("content.xml") {
        return false;
    }
    let mut rels = 0;
    let ok = parts.iter().filter(|(n, _)| n.ends_with(".rels")).all(|(n, d)| {
        rels += 1;
        // `word/_rels/document.xml.rels` speaks of paths from `word/`.
        let base = n.rsplit_once("_rels/").map_or("", |(b, _)| b);
        text(d).split("<Relationship ").skip(1).all(|r| {
            let r = r.split('>').next().unwrap_or_default();
            if r.contains("TargetMode=\"External\"") {
                return true;
            }
            let t = r.split("Target=\"").nth(1).and_then(|s| s.split('"').next()).unwrap_or_default();
            t.starts_with('#') || parts.contains_key(&path(base, &plain(t)))
        })
    });
    ok && rels > 0 && parts.contains_key("_rels/.rels")
}

fn plain(s: &str) -> String {
    s.replace("&amp;", "&").replace("%20", " ")
}

fn path(base: &str, target: &str) -> String {
    if let Some(t) = target.strip_prefix('/') {
        return t.to_string();
    }
    let mut v: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for s in target.split('/') {
        match s {
            ".." => {
                v.pop();
            }
            "." | "" => {}
            s => v.push(s),
        }
    }
    v.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut p = BTreeMap::new();
        p.insert("[Content_Types].xml".to_string(), b"<Types/>".to_vec());
        p.insert("_rels/.rels".to_string(), b"<Relationships><Relationship Id=\"a\" Target=\"word/document.xml\"/></Relationships>".to_vec());
        p.insert("word/document.xml".to_string(), "<w:document>long text </w:document>".repeat(200).into_bytes());
        p.insert("word/z.bin".to_string(), (0..5000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect());
        keep::write_package(&p).unwrap()
    }

    #[test]
    fn a_cut_package_gives_what_is_there() {
        let file = sample();
        let end = file.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        // Without the list at the end everything is still there.
        let r = package(&file[..end]).unwrap();
        assert!(r.whole);
        assert_eq!(keep::parts(&r.file), keep::parts(&file));
        // Without the end of a part, that part is missing.
        let r = package(&file[..end - 10]).unwrap();
        let parts = keep::parts(&r.file).unwrap();
        assert!(parts.contains_key("word/document.xml") && !parts.contains_key("word/z.bin"));
        assert!(r.whole, "nothing names the missing part");
        let doc = file.windows(17).position(|w| w == b"word/document.xml").unwrap();
        let r = package(&file[..doc + 40]).unwrap();
        assert!(!r.whole);
        assert!(package(b"PK\x03\x04").is_none() && package(b"text").is_none());
    }

    #[test]
    fn paths_of_relationships() {
        assert_eq!(path("word/", "media/a.png"), "word/media/a.png");
        assert_eq!(path("word/", "../customXml/item1.xml"), "customXml/item1.xml");
        assert_eq!(path("word/", "/word/a.xml"), "word/a.xml");
    }
}
