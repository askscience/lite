//! What a GGUF file says of itself: its quantization by its name, the parts
//! of a split one, and the few facts of its header that matter here (the
//! name, the kind of model, the longest conversation, the size of a token of
//! it in memory). Only the start of a file is read, never the weights.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// A part of a split file: `name-00002-of-00003.gguf`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// The name without the numbers and the extension.
    pub stem: String,
    pub index: u32,
    pub of: u32,
}

/// Reads a file name (no folder): its stem, and which part it is.
pub fn part_of(name: &str) -> Option<Part> {
    let stem = name.strip_suffix(".gguf").or_else(|| name.strip_suffix(".GGUF"))?;
    let split = (|| {
        let (rest, of) = stem.rsplit_once("-of-")?;
        let (base, index) = rest.rsplit_once('-')?;
        let num = |s: &str| if s.len() == 5 { s.parse::<u32>().ok() } else { None };
        Some(Part { stem: base.to_string(), index: num(index)?, of: num(of)? })
    })();
    Some(split.unwrap_or(Part { stem: stem.to_string(), index: 1, of: 1 }))
}

/// A quantization's name, alone: `Q4_K_M`, `IQ3_XXS`, `BF16`, `Q4_K_M-imat`
/// is none. The letters and figures, not the case.
fn is_quant(word: &str) -> bool {
    let w = word.to_ascii_uppercase();
    if matches!(w.as_str(), "BF16" | "F16" | "FP16" | "F32" | "FP32" | "MXFP4" | "NVFP4") {
        return true;
    }
    let body = w.strip_prefix("IQ").or_else(|| w.strip_prefix("TQ")).or_else(|| w.strip_prefix('Q'));
    let Some(body) = body else { return false };
    let mut c = body.chars();
    c.next().is_some_and(|d| d.is_ascii_digit()) && c.next().is_none_or(|u| u == '_') && c.all(|x| x.is_ascii_alphanumeric() || x == '_')
}

/// The quantization in a file's stem (`Qwen3-8B-UD-Q4_K_XL` is `Q4_K_XL`), empty when it names none.
pub fn quant_of(stem: &str) -> String {
    stem.rsplit(['-', '.']).find(|w| is_quant(w)).map(str::to_ascii_uppercase).unwrap_or_default()
}

/// Bits of a quantization's weights, by its name (0: unknown).
pub fn bits(quant: &str) -> u8 {
    match quant {
        "BF16" | "F16" | "FP16" => 16,
        "F32" | "FP32" => 32,
        "MXFP4" | "NVFP4" => 4,
        q => q.trim_start_matches(['I', 'T', 'Q']).chars().next().and_then(|c| c.to_digit(10)).unwrap_or(0) as u8,
    }
}

/// `general.file_type` as llama.cpp numbers it.
fn file_type(n: u64) -> &'static str {
    match n {
        0 => "F32",
        1 => "F16",
        2 => "Q4_0",
        3 => "Q4_1",
        7 => "Q8_0",
        8 => "Q5_0",
        9 => "Q5_1",
        10 => "Q2_K",
        11 => "Q3_K_S",
        12 => "Q3_K_M",
        13 => "Q3_K_L",
        14 => "Q4_K_S",
        15 => "Q4_K_M",
        16 => "Q5_K_S",
        17 => "Q5_K_M",
        18 => "Q6_K",
        19 => "IQ2_XXS",
        20 => "IQ2_XS",
        21 => "Q2_K_S",
        22 => "IQ3_XS",
        23 => "IQ3_XXS",
        24 => "IQ1_S",
        25 => "IQ4_NL",
        26 => "IQ3_S",
        27 => "IQ3_M",
        28 => "IQ2_S",
        29 => "IQ2_M",
        30 => "IQ4_XS",
        31 => "IQ1_M",
        32 => "BF16",
        _ => "",
    }
}

/// The header's facts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Header {
    pub name: String,
    /// `qwen3`, `gemma3`, `clip`…
    pub arch: String,
    pub quant: String,
    /// The longest conversation, tokens (0 unknown).
    pub context: u64,
    pub layers: u64,
    pub kv_heads: u64,
    pub head_dim: u64,
    /// It answers with vectors, not words.
    pub embedding: bool,
}

impl Header {
    /// Bytes a token of the conversation takes in memory (16-bit).
    pub fn kv_per_token(&self) -> u64 {
        self.layers.saturating_mul(self.kv_heads).saturating_mul(self.head_dim).saturating_mul(4)
    }

    /// A model one can write to (not a picture's, a voice's or an index's).
    pub fn chats(&self) -> bool {
        self.context > 0 && self.layers > 0 && !self.embedding && !matches!(self.arch.as_str(), "clip" | "bert" | "whisper" | "t5encoder")
    }
}

enum Val {
    Num(u64),
    Text(String),
    /// The largest number of a list of them.
    Most(u64),
    Skipped,
}

struct Reader<R> {
    r: R,
}

impl<R: Read + Seek> Reader<R> {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut b = [0u8; N];
        self.r.read_exact(&mut b).ok()?;
        Some(b)
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes().map(u64::from_le_bytes)
    }

    fn skip(&mut self, n: u64) -> Option<()> {
        self.r.seek(SeekFrom::Current(i64::try_from(n).ok()?)).ok().map(|_| ())
    }

    fn text(&mut self, most: u64) -> Option<String> {
        let n = self.u64()?;
        if n > most {
            self.skip(n)?;
            return Some(String::new());
        }
        let mut b = vec![0u8; n as usize];
        self.r.read_exact(&mut b).ok()?;
        Some(String::from_utf8_lossy(&b).into_owned())
    }

    fn number(&mut self, kind: u32) -> Option<u64> {
        Some(match kind {
            0 | 1 | 7 => self.bytes::<1>()?[0] as u64,
            2 | 3 => u16::from_le_bytes(self.bytes()?) as u64,
            4 | 5 => self.u32()? as u64,
            10 | 11 => self.u64()?,
            _ => return None,
        })
    }

    fn value(&mut self, kind: u32) -> Option<Val> {
        Some(match kind {
            6 => {
                self.skip(4)?;
                Val::Skipped
            }
            12 => {
                self.skip(8)?;
                Val::Skipped
            }
            8 => Val::Text(self.text(4096)?),
            9 => {
                let inner = self.u32()?;
                let n = self.u64()?;
                match inner {
                    8 => {
                        for _ in 0..n {
                            let l = self.u64()?;
                            self.skip(l)?;
                        }
                        Val::Skipped
                    }
                    6 => {
                        self.skip(n.checked_mul(4)?)?;
                        Val::Skipped
                    }
                    12 => {
                        self.skip(n.checked_mul(8)?)?;
                        Val::Skipped
                    }
                    // A short list of numbers: one a layer.
                    k if n <= 4096 => {
                        let mut most = 0;
                        for _ in 0..n {
                            most = most.max(self.number(k)?);
                        }
                        Val::Most(most)
                    }
                    k => {
                        let size = match k {
                            0 | 1 | 7 => 1,
                            2 | 3 => 2,
                            4 | 5 => 4,
                            10 | 11 => 8,
                            _ => return None,
                        };
                        self.skip(n.checked_mul(size)?)?;
                        Val::Skipped
                    }
                }
            }
            k => Val::Num(self.number(k)?),
        })
    }
}

/// Walks the header's pairs until `each` says stop (`false`). The position
/// handed over is where the value starts.
fn walk<R: Read + Seek>(r: R, mut each: impl FnMut(&str, Val, u64) -> bool) -> Option<()> {
    let mut r = Reader { r };
    if &r.bytes::<4>()? != b"GGUF" {
        return None;
    }
    let version = r.u32()?;
    if !(2..=3).contains(&version) {
        return None;
    }
    let _tensors = r.u64()?;
    let pairs = r.u64()?;
    if pairs > 100_000 {
        return None;
    }
    for _ in 0..pairs {
        let key = r.text(1024)?;
        let kind = r.u32()?;
        let at = r.r.stream_position().ok()?;
        let v = r.value(kind)?;
        if !each(&key, v, at) {
            break;
        }
    }
    Some(())
}

/// Reads the header of `path`; `None` when it is no GGUF file.
pub fn header(path: &Path) -> Option<Header> {
    let mut h = Header::default();
    let (mut embed, mut heads, mut key_len) = (0, 0, 0);
    walk(BufReader::new(File::open(path).ok()?), |key, v, _| {
        // The words of the model come last and are long: nothing here needs them.
        if key.starts_with("tokenizer.") {
            return false;
        }
        let n = match &v {
            Val::Num(n) | Val::Most(n) => *n,
            _ => 0,
        };
        match key {
            "general.name" => {
                if let Val::Text(t) = v {
                    h.name = t;
                }
            }
            "general.architecture" => {
                if let Val::Text(t) = v {
                    h.arch = t;
                }
            }
            "general.file_type" => h.quant = file_type(n).to_string(),
            k => match k.rsplit_once('.') {
                // `<arch>.attention.head_count` and the like; a nested part
                // (a vision tower) has a longer name.
                Some((_, "context_length")) => h.context = n,
                Some((_, "block_count")) if h.layers == 0 => h.layers = n,
                Some((_, "embedding_length")) if embed == 0 => embed = n,
                Some((a, "head_count")) if a.ends_with(".attention") && heads == 0 => heads = n,
                Some((a, "head_count_kv")) if a.ends_with(".attention") => h.kv_heads = n,
                Some((a, "key_length")) if a.ends_with(".attention") => key_len = n,
                Some((_, "pooling_type")) => h.embedding = n != 0,
                _ => {}
            },
        }
        true
    })?;
    if h.kv_heads == 0 {
        h.kv_heads = heads;
    }
    h.head_dim = if key_len > 0 { key_len } else { embed.checked_div(heads).unwrap_or(0) };
    Some(h)
}

/// Where the number `key` is in the file, and its value (a 32-bit one).
pub fn find_u32(path: &Path, key: &str) -> Option<(u64, u32)> {
    let mut found = None;
    walk(BufReader::new(File::open(path).ok()?), |k, v, at| {
        if k == key {
            if let Val::Num(n) = v {
                found = Some((at, n as u32));
            }
            return false;
        }
        true
    })?;
    found
}

/// A GGUF header for the tests: numbers and texts.
#[cfg(test)]
pub fn fake(pairs: &[(&str, serde_json::Value)], tail: usize) -> Vec<u8> {
    let mut b = b"GGUF".to_vec();
    b.extend(3u32.to_le_bytes());
    b.extend(0u64.to_le_bytes());
    b.extend((pairs.len() as u64).to_le_bytes());
    let text = |b: &mut Vec<u8>, s: &str| {
        b.extend((s.len() as u64).to_le_bytes());
        b.extend(s.as_bytes());
    };
    for (k, v) in pairs {
        text(&mut b, k);
        match v {
            serde_json::Value::String(s) => {
                b.extend(8u32.to_le_bytes());
                text(&mut b, s);
            }
            serde_json::Value::Array(a) => {
                b.extend(9u32.to_le_bytes());
                b.extend(4u32.to_le_bytes());
                b.extend((a.len() as u64).to_le_bytes());
                for n in a {
                    b.extend((n.as_u64().unwrap() as u32).to_le_bytes());
                }
            }
            n => {
                b.extend(4u32.to_le_bytes());
                b.extend((n.as_u64().unwrap() as u32).to_le_bytes());
            }
        }
    }
    b.resize(b.len() + tail, 7);
    b
}

/// A small chat model's file for the tests.
#[cfg(test)]
pub fn fake_chat(name: &str, tail: usize) -> Vec<u8> {
    use serde_json::json;
    fake(
        &[
            ("general.architecture", json!("qwen3")),
            ("general.name", json!(name)),
            ("general.file_type", json!(15)),
            ("qwen3.block_count", json!(36)),
            ("qwen3.context_length", json!(40960)),
            ("qwen3.embedding_length", json!(4096)),
            ("qwen3.attention.head_count", json!(32)),
            ("qwen3.attention.head_count_kv", json!([8, 8])),
            ("qwen3.attention.key_length", json!(128)),
            ("tokenizer.ggml.model", json!("gpt2")),
        ],
        tail,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_tell_the_quantization() {
        for (stem, q, b) in [
            ("Qwen3-8B-Q4_K_M", "Q4_K_M", 4),
            ("Qwen3-8B-UD-Q4_K_XL", "Q4_K_XL", 4),
            ("Qwen3-8B-UD-IQ1_S", "IQ1_S", 1),
            ("model.q8_0", "Q8_0", 8),
            ("Qwen3-Coder-30B-A3B-Instruct-UD-TQ1_0", "TQ1_0", 1),
            ("gpt-oss-20b-MXFP4", "MXFP4", 4),
            ("Qwen3-8B-BF16", "BF16", 16),
            ("yue2-lm-Q4_K_M-imat", "Q4_K_M", 4),
            ("Mistral-7B-Instruct", "", 0),
            ("Qwen3-8B", "", 0),
        ] {
            assert_eq!((quant_of(stem).as_str(), bits(&quant_of(stem))), (q, b), "{stem}");
        }
    }

    #[test]
    fn parts_of_a_split_file() {
        assert_eq!(part_of("a-BF16-00002-of-00003.gguf"), Some(Part { stem: "a-BF16".into(), index: 2, of: 3 }));
        assert_eq!(part_of("best-of-all.gguf"), Some(Part { stem: "best-of-all".into(), index: 1, of: 1 }));
        assert_eq!(part_of("README.md"), None);
    }

    #[test]
    fn a_header_is_read_without_the_weights() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.gguf");
        std::fs::write(&p, fake_chat("Qwen3 8B", 64)).unwrap();
        let h = header(&p).unwrap();
        assert_eq!((h.name.as_str(), h.quant.as_str(), h.context), ("Qwen3 8B", "Q4_K_M", 40960));
        assert_eq!(h.kv_per_token(), 147_456);
        assert!(h.chats());
        // Where a number is, to change it in place.
        let (at, n) = find_u32(&p, "qwen3.block_count").unwrap();
        assert_eq!((n, &std::fs::read(&p).unwrap()[at as usize..at as usize + 4]), (36, &36u32.to_le_bytes()[..]));
        // A vision tower, a text file and a damaged header.
        std::fs::write(&p, fake(&[("general.architecture", json!("clip"))], 0)).unwrap();
        assert!(!header(&p).unwrap().chats());
        std::fs::write(&p, "hello").unwrap();
        assert!(header(&p).is_none());
        std::fs::write(&p, &fake_chat("x", 0)[..60]).unwrap();
        assert!(header(&p).is_none());
    }
}
