//! One number out of a GGUF file's header: which quantization a converted
//! model is ([`crate::strata`]), the tiles of YuE2's decoder
//! ([`crate::downloads`]). Only the start of a file is read.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

struct Reader(BufReader<File>);

impl Reader {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut b = [0u8; N];
        self.0.read_exact(&mut b).ok()?;
        Some(b)
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes().map(u64::from_le_bytes)
    }

    fn skip(&mut self, n: u64) -> Option<()> {
        self.0.seek(SeekFrom::Current(i64::try_from(n).ok()?)).ok().map(|_| ())
    }

    /// Goes past a value of this kind.
    fn pass(&mut self, kind: u32) -> Option<()> {
        match kind {
            // A text; a list of a kind.
            8 => {
                let n = self.u64()?;
                self.skip(n)
            }
            9 => {
                let (inner, n) = (self.u32()?, self.u64()?);
                match width(inner) {
                    Some(w) => self.skip(n.checked_mul(w)?),
                    None if inner == 8 => (0..n).try_for_each(|_| self.pass(8)),
                    None => None,
                }
            }
            k => self.skip(width(k)?),
        }
    }
}

/// Bytes of a value that has a fixed size.
fn width(kind: u32) -> Option<u64> {
    match kind {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

/// Where the 32-bit number `key` is in the file, and its value.
pub fn find_u32(path: &Path, key: &str) -> Option<(u64, u32)> {
    let mut r = Reader(BufReader::new(File::open(path).ok()?));
    if &r.bytes::<4>()? != b"GGUF" || !(2..=3).contains(&r.u32()?) {
        return None;
    }
    let _tensors = r.u64()?;
    for _ in 0..r.u64()?.min(100_000) {
        let len = usize::try_from(r.u64()?).ok().filter(|n| *n <= 1024)?;
        let mut name = vec![0u8; len];
        r.0.read_exact(&mut name).ok()?;
        let kind = r.u32()?;
        if name == key.as_bytes() {
            let at = r.0.stream_position().ok()?;
            return if matches!(kind, 4 | 5) { Some((at, r.u32()?)) } else { None };
        }
        r.pass(kind)?;
    }
    None
}

/// Bits of the weights by `general.file_type`, as llama.cpp numbers it:
/// 2, 3 or 4, else `None`.
pub fn bits(path: &Path) -> Option<u8> {
    match find_u32(path, "general.file_type")?.1 {
        10 | 19..=21 | 28 | 29 => Some(2),
        11..=13 | 22 | 23 | 26 | 27 => Some(3),
        2 | 3 | 14 | 15 | 25 | 30 => Some(4),
        _ => None,
    }
}

/// A header for the tests: a text, a list of texts, then these numbers.
#[cfg(test)]
pub fn fake(numbers: &[(&str, u32)], tail: usize) -> Vec<u8> {
    let mut b = b"GGUF".to_vec();
    b.extend(3u32.to_le_bytes());
    b.extend(0u64.to_le_bytes());
    b.extend((numbers.len() as u64 + 2).to_le_bytes());
    let text = |b: &mut Vec<u8>, s: &str| {
        b.extend((s.len() as u64).to_le_bytes());
        b.extend(s.as_bytes());
    };
    text(&mut b, "general.architecture");
    b.extend(8u32.to_le_bytes());
    text(&mut b, "test");
    text(&mut b, "general.languages");
    b.extend(9u32.to_le_bytes());
    b.extend(8u32.to_le_bytes());
    b.extend(2u64.to_le_bytes());
    text(&mut b, "en");
    text(&mut b, "it");
    for (k, v) in numbers {
        text(&mut b, k);
        b.extend(4u32.to_le_bytes());
        b.extend(v.to_le_bytes());
    }
    b.resize(b.len() + tail, 0);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_found_and_a_damaged_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.gguf");
        let data = fake(&[("a", 7), ("general.file_type", 11)], 50);
        std::fs::write(&p, &data).unwrap();
        let (at, n) = find_u32(&p, "general.file_type").unwrap();
        assert_eq!((n, &data[at as usize..at as usize + 4]), (11, &11u32.to_le_bytes()[..]));
        assert_eq!((bits(&p), find_u32(&p, "b"), find_u32(&p, "general.architecture")), (Some(3), None, None));
        std::fs::write(&p, &data[..60]).unwrap();
        assert!(bits(&p).is_none());
        std::fs::write(&p, "hello").unwrap();
        assert!(bits(&p).is_none());
    }
}
