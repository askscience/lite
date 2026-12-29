//! Fermion's `neutrino-2-server.weights` made into the GGUF the engine reads, for when the
//! file that is already converted is gone from the network.
//!
//! The weights stay as they are: the bits of the experts, of the attention and of the output
//! table are put in the order the engine's shaders read them. Only the token embeddings are
//! computed, to 8 bits; the arithmetic is plain IEEE on every processor, so the file that comes
//! out is the same everywhere ([`super::install::CONVERTED_SHA`]).
//!
//! A port to Rust of `convert_neutrino2_to_gguf.py` of <https://github.com/danslo/neutrino2-vulkan>
//! (MIT), whose `FORMAT.md` describes both files. `rotations.bin` holds the format's
//! constants: for each of the 24 layers the signs (a bit each) and the small orthogonal matrix
//! of gate+up, down, attention input and attention output, then those of the output table and of
//! the embeddings. It and `chat_template.jinja` come from Fermion's runtime (Apache-2.0).

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;

use serde_json::Value;
use sha2::{Digest, Sha256};

const LAYERS: usize = 24;
const EMBD: usize = 2304;
const FF: usize = 1152;
const EXPERTS: usize = 128;
/// Weights and steps of a tile: four weights a step.
const TILE: usize = 576;
const STEPS: usize = 144;
/// The codebook's entries are integers over this.
const SCALE: f32 = 36.0;
const HEADER: u64 = 272_736;
const VOCAB: usize = 200_058;
const ALIGN: u64 = 32;

const F32: u32 = 0;
const F16: u32 = 1;
const Q8_0: u32 = 8;
const I32: u32 = 26;

type Res<T> = Result<T, String>;

/* ── the source ───────────────────────────────────────────────── */

struct Entry {
    at: u64,
    len: usize,
    /// `[scope, name, kind, dtype, shape]`; a constant has its value as shape.
    meta: Value,
}

struct Weights {
    file: File,
    order: Vec<(String, String)>,
    entries: HashMap<(String, String), Entry>,
}

impl Weights {
    fn open(path: &Path) -> Res<Weights> {
        let file = File::open(path).map_err(text)?;
        let mut head = [0u8; 44];
        file.read_exact_at(&mut head, 0).map_err(text)?;
        if &head[..8] != b"FERMV510" {
            return Err("not Neutrino-2's server weights".into());
        }
        let n = u32::from_le_bytes([head[8], head[9], head[10], head[11]]) as usize;
        if n as u64 > HEADER - 44 {
            return Err("the list of the weights is damaged".into());
        }
        let mut packed = vec![0u8; n];
        file.read_exact_at(&mut packed, 44).map_err(text)?;
        if Sha256::digest(&packed)[..] != head[12..44] {
            return Err("the list of the weights is damaged".into());
        }
        let mut json = Vec::new();
        flate2::read::ZlibDecoder::new(&packed[..]).take(64 << 20).read_to_end(&mut json).map_err(text)?;
        let man: Value = serde_json::from_slice(&json).map_err(text)?;
        if man["format"] != "fermion_v51_wire_v1" || man["header_bytes"] != HEADER {
            return Err("an unknown version of the weights".into());
        }
        let (mut order, mut entries, mut at) = (Vec::new(), HashMap::new(), HEADER);
        for e in man["entries"].as_array().ok_or("no list of weights")? {
            let len = e[1].as_u64().ok_or("a weight without a size")?;
            let key = (word(&e[0][0])?, word(&e[0][1])?);
            order.push(key.clone());
            entries.insert(key, Entry { at, len: len as usize, meta: e[0].clone() });
            at = at.checked_add(len).ok_or("a weight of an impossible size")?;
        }
        if file.metadata().map_err(text)?.len() != at {
            return Err("the weights are incomplete".into());
        }
        Ok(Weights { file, order, entries })
    }

    fn entry(&self, scope: &str, name: &str) -> Res<&Entry> {
        self.entries.get(&(scope.to_string(), name.to_string())).ok_or_else(|| format!("{scope}/{name} is missing"))
    }

    fn read(&self, scope: &str, name: &str) -> Res<Vec<u8>> {
        let e = self.entry(scope, name)?;
        let mut b = vec![0u8; e.len];
        self.file.read_exact_at(&mut b, e.at).map_err(text)?;
        Ok(b)
    }

    /// A number that is part of the list.
    fn number(&self, scope: &str, name: &str) -> Res<usize> {
        self.entry(scope, name)?.meta[4].as_u64().map(|n| n as usize).ok_or_else(|| format!("{scope}/{name} is no number"))
    }

    fn shape(&self, scope: &str, name: &str) -> Res<Vec<usize>> {
        dims(&self.entry(scope, name)?.meta[4])
    }
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn word(v: &Value) -> Res<String> {
    v.as_str().map(str::to_string).ok_or_else(|| "a weight without a name".into())
}

fn dims(v: &Value) -> Res<Vec<usize>> {
    v.as_array().and_then(|a| a.iter().map(|n| n.as_u64().map(|n| n as usize)).collect()).ok_or_else(|| "a weight without a shape".into())
}

/// `len` bytes from the front of `b`.
fn take<'a>(b: &mut &'a [u8], len: usize) -> Res<&'a [u8]> {
    let (a, rest) = b.split_at_checked(len).ok_or("a weight is shorter than it should be")?;
    *b = rest;
    Ok(a)
}

/* ── numbers ──────────────────────────────────────────────────── */

fn u16s(b: &[u8]) -> impl Iterator<Item = u16> + '_ {
    b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]))
}

/// A half as a float: every half has one.
fn half(h: u16) -> f32 {
    let (sign, exp, man) = ((h as u32 >> 15) << 31, h as u32 >> 10 & 31, h as u32 & 1023);
    match exp {
        0 => f32::from_bits(sign | (man as f32 / 16_777_216.0).to_bits()),
        31 => f32::from_bits(sign | 0x7f80_0000 | man << 13),
        _ => f32::from_bits(sign | (exp + 112) << 23 | man << 13),
    }
}

/// The nearest half, ties to even.
fn to_half(f: f32) -> u16 {
    let b = f.to_bits();
    let (sign, a) = ((b >> 16 & 0x8000) as u16, b & 0x7fff_ffff);
    if a >= 0x4780_0000 {
        return sign | 0x7c00;
    }
    let (kept, shift) = if a >= 0x3880_0000 {
        (a - 0x3800_0000, 13)
    } else {
        // Subnormal: the hidden bit moves into the fraction.
        let e = a >> 23;
        if e < 102 {
            return sign;
        }
        (a & 0x007f_ffff | 0x0080_0000, 126 - e)
    };
    let (q, rest, mid) = (kept >> shift, kept & ((1 << shift) - 1), 1 << (shift - 1));
    sign | (q + (rest > mid || rest == mid && q & 1 == 1) as u32) as u16
}

/// Normal-float centroids by the number of bits: the positive half.
const NF3: [f32; 4] = [0.2450942, 0.7560053, 1.3439093, 2.1519456];
const NF4: [f32; 8] = [0.128395, 0.3880483, 0.6567591, 0.9423405, 1.2562312, 1.6180464, 2.0690172, 2.7325895];
const NF5: [f32; 16] =
    [0.0659805, 0.1983227, 0.331824, 0.4673115, 0.6057003, 0.7480425, 0.8955948, 1.0499164, 1.2130193, 1.3876137, 1.5775354, 1.7885486, 2.0300245, 2.3189867, 2.6922829, 3.2617583];

fn centroids(bits: usize) -> Vec<f32> {
    let half: &[f32] = match bits {
        3 => &NF3,
        4 => &NF4,
        _ => &NF5,
    };
    half.iter().rev().map(|c| -c).chain(half.iter().copied()).collect()
}

/// The centroids of each pair of codes as two signed bytes, for 3, 4 and 5 bits, then what
/// makes each kind a number again.
fn nf_table() -> Vec<u8> {
    // The factors that round them best.
    const FACTOR: [(usize, f64); 3] = [(3, 40.921), (4, 44.544), (5, 36.128)];
    let mut out = Vec::new();
    for (bits, f) in FACTOR {
        let c: Vec<u8> = centroids(bits).iter().map(|c| (*c as f64 * f).round_ties_even() as i8 as u8).collect();
        for hi in &c {
            for lo in &c {
                out.extend([*lo, *hi, 0, 0]);
            }
        }
    }
    for (_, f) in FACTOR {
        out.extend((1.0 / f as f32).to_le_bytes());
    }
    out
}

/* ── rotations ────────────────────────────────────────────────── */

/// Matrices are stored as `W R` with `R = diag(signs) (Q^T kron H)`.
struct Rotation {
    signs: Vec<f32>,
    q: Vec<f32>,
}

impl Rotation {
    fn side(&self) -> usize {
        self.q.len().isqrt()
    }

    /// A row back out of the rotation: `row R^T`.
    fn undo(&self, row: &mut [f32], tmp: &mut Vec<f64>) {
        let (n, k) = (self.side(), row.len() / self.side());
        tmp.clear();
        tmp.resize(row.len(), 0.0);
        for (i, part) in row.chunks_exact(k).enumerate() {
            for (j, out) in tmp.chunks_exact_mut(k).enumerate() {
                let q = self.q[i * n + j] as f64;
                for (o, x) in out.iter_mut().zip(part) {
                    *o += *x as f64 * q;
                }
            }
        }
        let norm = 1.0 / (k as f64).sqrt();
        for part in tmp.chunks_exact_mut(k) {
            hadamard(part);
        }
        for ((r, t), s) in row.iter_mut().zip(tmp.iter()).zip(&self.signs) {
            *r = (t * norm) as f32 * s;
        }
    }
}

/// The Sylvester-Hadamard transform, not scaled.
fn hadamard(x: &mut [f64]) {
    let mut h = 1;
    while h < x.len() {
        for pair in x.chunks_exact_mut(2 * h) {
            let (a, b) = pair.split_at_mut(h);
            for (a, b) in a.iter_mut().zip(b) {
                (*a, *b) = (*a + *b, *a - *b);
            }
        }
        h *= 2;
    }
}

struct Rotations {
    /// Of a layer: gate+up, down, attention input, attention output.
    layers: Vec<[Rotation; 4]>,
    head: Rotation,
    embed: Rotation,
}

fn rotations() -> Rotations {
    let mut b: &[u8] = include_bytes!("rotations.bin");
    let mut next = |n: usize, side: usize| {
        let (bits, rest) = b.split_at(n / 8);
        let (q, rest) = rest.split_at(side * side * 4);
        b = rest;
        Rotation { signs: (0..n).map(|i| if bits[i / 8] >> (i % 8) & 1 == 1 { 1.0 } else { -1.0 }).collect(), q: q.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect() }
    };
    let layers = (0..LAYERS).map(|_| [next(EMBD, 9), next(FF, 9), next(EMBD, 9), next(3072, 3)]).collect();
    Rotations { layers, head: next(EMBD, 9), embed: next(EMBD, 9) }
}

/* ── layouts of the engine ────────────────────────────────────── */

fn tile_words(rate: usize) -> usize {
    (STEPS * rate).div_ceil(32)
}

/// Tiles as the shader reads them: 32-bit words with the first bit on top, the words of 32
/// rows interleaved. A tile of an odd rate is half a word short: its last 16 bits go in front.
fn pack_tiles(tiles: &[u8], rate: usize, rows: usize) -> Vec<u8> {
    let (size, words) = (18 * rate, tile_words(rate));
    let per_row = tiles.len() / size / rows;
    let mut out = Vec::with_capacity(tiles.len() / size * words * 4);
    let skip = if rate % 2 == 1 { 2 } else { 0 };
    for block in tiles.chunks_exact(32 * per_row * size) {
        for t in 0..per_row {
            for w in 0..words {
                for row in 0..32 {
                    let tile = &block[(row * per_row + t) * size..][..size];
                    // From the lowest byte of the word: the last of the four.
                    for i in (0..4).rev() {
                        let at = w * 4 + i;
                        out.push(if at < skip { tile[size - skip + at] } else { tile[at - skip] });
                    }
                }
            }
        }
    }
    out
}

/// Codes and scales as the shader reads them: for 32 rows and a group of columns the
/// scales, then the codes, the words of the rows interleaved.
fn pack_nf(codes: &[u8], scales: &[u8], (rows, cols, bits, group): (usize, usize, usize, usize)) -> Vec<u8> {
    let (groups, words) = (cols / group, group * bits / 32);
    let mut out = Vec::with_capacity(codes.len() + scales.len());
    for block in 0..rows / 32 {
        for g in 0..groups {
            for r in 0..32 {
                let at = ((block * 32 + r) * groups + g) * 2;
                out.extend(&scales[at..at + 2]);
            }
            for w in 0..words {
                for r in 0..32 {
                    let at = (((block * 32 + r) * groups + g) * words + w) * 4;
                    out.extend(&codes[at..at + 4]);
                }
            }
        }
    }
    out
}

/// The output table or the embeddings: a tier for each token, then the rows by tier.
struct Vocab {
    /// The row of each token among all the rows, sorted by tier.
    rows: Vec<u32>,
    n4: usize,
    n3: usize,
    tail: usize,
    rate: usize,
    q4: Vec<u8>,
    s4: Vec<u8>,
    q3: Vec<u8>,
    s3: Vec<u8>,
    tiles: Vec<u8>,
    alpha: Vec<u8>,
    /// The special tokens, half of a float each.
    rest: Vec<u8>,
}

impl Vocab {
    fn read(w: &Weights, scope: &str) -> Res<Vocab> {
        let blob = w.read(scope, "vocab_v51")?;
        let m = &w.entry(scope, "vocab_v51")?.meta[3];
        let n = |k: &str| m[k].as_u64().map(|n| n as usize).ok_or_else(|| format!("{scope}: no {k}"));
        let (start, n4, n3, tail, rate) = (n("vb_start")?, n("n_q4")?, n("n_q3")?, n("n_tail")?, n("tail_r")?);
        if n("NV")? != VOCAB || n("C")? != EMBD || n("q4_g")? != 128 || n("q3_g")? != 128 || n4 + n3 + tail != start || start > VOCAB || !(4..=8).contains(&rate) {
            return Err(format!("{scope}: an unknown layout"));
        }
        let mut b = &blob[..];
        let tiers = take(&mut b, start / 4)?;
        let mut next = [0, n4, n4 + n3];
        let mut rows = Vec::with_capacity(VOCAB);
        for i in 0..start {
            let at = next.get_mut((tiers[i / 4] >> (i % 4 * 2) & 3) as usize).ok_or_else(|| format!("{scope}: an unknown tier"))?;
            rows.push(*at as u32);
            *at += 1;
        }
        if next != [n4, n4 + n3, start] {
            return Err(format!("{scope}: the tiers do not add up"));
        }
        rows.extend(start as u32..VOCAB as u32);
        let mut part = |len: usize| take(&mut b, len).map(<[u8]>::to_vec);
        let v = Vocab {
            rows,
            n4,
            n3,
            tail,
            rate,
            q4: part(n4 * EMBD / 2)?,
            s4: part(n4 * EMBD / 64)?,
            q3: part(n3 * EMBD * 3 / 8)?,
            s3: part(n3 * EMBD / 64)?,
            tiles: part(tail * EMBD / TILE * 18 * rate)?,
            alpha: part(tail * 2)?,
            rest: part((VOCAB - start) * EMBD * 2)?,
        };
        if b.is_empty() {
            Ok(v)
        } else {
            Err(format!("{scope}: longer than it should be"))
        }
    }

    /// The numbers of a token.
    fn row(&self, token: usize, lut: &[u8], rot: &Rotation, out: &mut [f32], tmp: &mut Vec<f64>) {
        let at = self.rows[token] as usize;
        let start = self.n4 + self.n3 + self.tail;
        if at >= start {
            for (o, v) in out.iter_mut().zip(u16s(&self.rest[(at - start) * EMBD * 2..])) {
                *o = f32::from_bits((v as u32) << 16);
            }
            return;
        }
        if at < self.n4 + self.n3 {
            let (codes, scales, at, bits, cent): (_, _, _, usize, &[f32]) = if at < self.n4 { (&self.q4, &self.s4, at, 4, &NF4) } else { (&self.q3, &self.s3, at - self.n4, 3, &NF3) };
            let codes = &codes[at * EMBD * bits / 8..][..EMBD * bits / 8];
            let scales = &scales[at * EMBD / 64..][..EMBD / 64];
            for (i, o) in out.iter_mut().enumerate() {
                let bit = i * bits;
                let two = codes[bit / 8] as u32 | (*codes.get(bit / 8 + 1).unwrap_or(&0) as u32) << 8;
                let code = (two >> (bit % 8)) as usize & ((1 << bits) - 1);
                let c = if code < cent.len() { -cent[cent.len() - 1 - code] } else { cent[code - cent.len()] };
                *o = c * half(u16::from_le_bytes([scales[i / 128 * 2], scales[i / 128 * 2 + 1]]));
            }
        } else {
            let at = at - self.n4 - self.n3;
            let size = 18 * self.rate;
            let alpha = half(u16::from_le_bytes([self.alpha[at * 2], self.alpha[at * 2 + 1]]));
            for (tile, out) in self.tiles[at * EMBD / TILE * size..].chunks_exact(size).zip(out.chunks_exact_mut(TILE)) {
                trellis(tile, self.rate, lut, alpha, out);
            }
        }
        rot.undo(out, tmp);
    }
}

/// A tile's weights. It is a circular string of bits, the highest first; the state of a step
/// is the 16 bits that end with the step's own.
fn trellis(tile: &[u8], rate: usize, lut: &[u8], alpha: f32, out: &mut [f32]) {
    let bits = STEPS * rate;
    for (step, out) in out.chunks_exact_mut(4).enumerate() {
        let off = (step * rate + rate + bits - 16) % bits;
        let byte = |i: usize| tile[(off / 8 + i) % tile.len()] as u32;
        let mut m = (byte(0) << 16 | byte(1) << 8 | byte(2)) >> (8 - off % 8) & 0xffff;
        m ^= m >> 8;
        m = (m * 0x88b5) & 0xffff;
        m ^= m >> 7;
        m = (m * 0xdb2d) & 0xffff;
        m ^= m >> 9;
        let four = &lut[(m as usize & 1023) * 4..][..4];
        for (k, o) in out.iter_mut().enumerate() {
            let v = four[(k + (m >> 14) as usize) & 3] as i8 as f32 / SCALE;
            *o = if m >> (10 + k) & 1 == 1 { -v } else { v } * alpha;
        }
    }
}

/// A row as blocks of 32 values: a scale, then a byte for each.
fn q8(row: &[f32], out: &mut [u8]) {
    for (x, o) in row.chunks_exact(32).zip(out.chunks_exact_mut(34)) {
        let d = x.iter().fold(0f32, |m, v| m.max(v.abs())) / 127.0;
        let id = if d == 0.0 { 0.0 } else { 1.0 / d };
        o[..2].copy_from_slice(&to_half(d).to_le_bytes());
        for (v, o) in x.iter().zip(&mut o[2..]) {
            *o = (v * id).round() as i8 as u8;
        }
    }
}

/* ── the output ───────────────────────────────────────────────── */

/// Header values, in GGUF's encoding.
#[derive(Default)]
struct Keys {
    bytes: Vec<u8>,
    count: u64,
}

fn put_str(b: &mut Vec<u8>, s: &str) {
    b.extend((s.len() as u64).to_le_bytes());
    b.extend(s.as_bytes());
}

impl Keys {
    fn key(&mut self, k: &str, kind: u32) -> &mut Vec<u8> {
        self.count += 1;
        put_str(&mut self.bytes, k);
        self.bytes.extend(kind.to_le_bytes());
        &mut self.bytes
    }

    fn u32(&mut self, k: &str, v: u32) {
        self.key(k, 4).extend(v.to_le_bytes());
    }

    fn f32(&mut self, k: &str, v: f32) {
        self.key(k, 6).extend(v.to_le_bytes());
    }

    fn bool(&mut self, k: &str, v: bool) {
        self.key(k, 7).push(v as u8);
    }

    fn str(&mut self, k: &str, v: &str) {
        put_str(self.key(k, 8), v);
    }

    fn list(&mut self, k: &str, kind: u32, len: usize) -> &mut Vec<u8> {
        let b = self.key(k, 9);
        b.extend(kind.to_le_bytes());
        b.extend((len as u64).to_le_bytes());
        b
    }

    fn i32s(&mut self, k: &str, v: &[i32]) {
        let b = self.list(k, 5, v.len());
        v.iter().for_each(|n| b.extend(n.to_le_bytes()));
    }

    fn strs(&mut self, k: &str, v: &[String]) {
        let b = self.list(k, 8, v.len());
        v.iter().for_each(|s| put_str(b, s));
    }
}

const ARCH: &str = "inkling2_loop";

fn keys(tokenizer: &[u8]) -> Res<Keys> {
    let mut k = Keys::default();
    k.str("general.architecture", ARCH);
    for (n, v) in [
        ("type", "model"),
        ("name", "Neutrino 2"),
        ("basename", "Neutrino-2"),
        ("license", "other"),
        ("license.name", "Fermion Community License 1.1"),
        ("license.link", super::LICENSE_URL),
        ("description", "Converted from Fermion Research's neutrino-2-server.weights (packed). Powered by Neutrino, Fermion Research"),
    ] {
        k.str(&format!("general.{n}"), v);
    }
    for (n, v) in [
        ("block_count", LAYERS as u32),
        ("context_length", 131_072),
        ("embedding_length", EMBD as u32),
        ("feed_forward_length", FF as u32),
        ("expert_count", EXPERTS as u32),
        ("expert_used_count", 8),
        ("expert_feed_forward_length", FF as u32),
        ("attention.key_length", 128),
        ("attention.value_length", 128),
        ("attention.key_length_swa", 128),
        ("attention.value_length_swa", 128),
        ("vocab_size", VOCAB as u32),
        ("vocab_size_unpadded", VOCAB as u32),
        ("rope.dimension_count", 0),
        ("attention.sliding_window", 1024),
        ("shortconv.l_cache", 4),
        ("attn_res.block_size", 6),
        ("attention.relative_length", 16),
        ("attention.relative_extent", 1024),
        ("attention.log_scale_floor", 8192),
        ("loop.start", 6),
        ("loop.end", 18),
        ("loop.count", 3),
        ("loop.gate_rank", 64),
    ] {
        k.u32(&format!("{ARCH}.{n}"), v);
    }
    for (n, v) in [
        ("attention.layer_norm_rms_epsilon", 1e-6),
        ("expert_weights_scale", 8.0),
        ("activation.situ_beta", 4.0),
        ("activation.situ_linear_beta", 25.0),
        ("final_logit_softcapping", 30.0),
        ("attention.qk_clip", 22.627_417),
        ("attention.relative_clip", 8.0),
        ("attention.log_scale_alpha", 0.1),
    ] {
        k.f32(&format!("{ARCH}.{n}"), v);
    }
    k.i32s(&format!("{ARCH}.attention.head_count"), &[24; LAYERS]);
    k.i32s(&format!("{ARCH}.attention.head_count_kv"), &[8; LAYERS]);
    // Every sixth layer sees the whole text, the others a window.
    k.list(&format!("{ARCH}.attention.sliding_window_pattern"), 7, LAYERS).extend((0..LAYERS).map(|i| (i % 6 != 5) as u8));
    k.bool(&format!("{ARCH}.loop.varying"), false);
    tokens(&mut k, tokenizer)?;
    k.u32("general.quantization_version", 2);
    Ok(k)
}

/// The tokenizer, from its `tokenizer.json`.
fn tokens(k: &mut Keys, json: &[u8]) -> Res<()> {
    const PAD: i32 = 5;
    let t: Value = serde_json::from_slice(json).map_err(text)?;
    let (mut names, mut kinds): (Vec<Option<String>>, Vec<i32>) = (vec![None; VOCAB], vec![PAD; VOCAB]);
    let mut put = |id: Option<u64>, name: &str, kind: i32| {
        if let Some(i) = id.map(|i| i as usize).filter(|i| *i < VOCAB) {
            names[i] = Some(name.into());
            kinds[i] = kind;
        }
    };
    for (name, id) in t["model"]["vocab"].as_object().ok_or("the tokenizer has no vocabulary")? {
        put(id.as_u64(), name, 1);
    }
    for a in t["added_tokens"].as_array().ok_or("the tokenizer has no added tokens")? {
        put(a["id"].as_u64(), a["content"].as_str().unwrap_or(""), if a["special"] == true { 3 } else { 4 });
    }
    let names: Vec<String> = names.into_iter().enumerate().map(|(i, n)| n.unwrap_or_else(|| format!("[PAD{i}]"))).collect();
    let merges = t["model"]["merges"].as_array().ok_or("the tokenizer has no merges")?;
    let merges: Vec<String> = merges
        .iter()
        .map(|m| match m {
            Value::Array(p) => p.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
            m => m.as_str().unwrap_or("").to_string(),
        })
        .collect();
    k.str("tokenizer.ggml.model", "gpt2");
    k.str("tokenizer.ggml.pre", "inkling2");
    k.strs("tokenizer.ggml.tokens", &names);
    k.i32s("tokenizer.ggml.token_type", &kinds);
    k.strs("tokenizer.ggml.merges", &merges);
    k.u32("tokenizer.ggml.eos_token_id", 200_006);
    k.u32("tokenizer.ggml.eot_token_id", 200_006);
    k.u32("tokenizer.ggml.padding_token_id", 199_999);
    k.bool("tokenizer.ggml.add_bos_token", false);
    k.bool("tokenizer.ggml.add_eos_token", false);
    k.str("tokenizer.chat_template", include_str!("chat_template.jinja"));
    Ok(())
}

type Sink<'a> = &'a mut dyn FnMut(&[u8]) -> Res<()>;
type Make<'a> = Box<dyn Fn(Sink) -> Res<()> + 'a>;

struct Tensor<'a> {
    name: String,
    /// The fastest dimension last, as in the source.
    shape: Vec<usize>,
    kind: u32,
    make: Make<'a>,
}

impl Tensor<'_> {
    fn bytes(&self) -> u64 {
        let n: u64 = self.shape.iter().map(|d| *d as u64).product();
        match self.kind {
            F16 => n * 2,
            Q8_0 => n / 32 * 34,
            _ => n * 4,
        }
    }
}

#[derive(Default)]
struct Plan<'a>(Vec<Tensor<'a>>);

impl<'a> Plan<'a> {
    fn add(&mut self, name: impl Into<String>, shape: &[usize], kind: u32, make: impl Fn(Sink) -> Res<()> + 'a) {
        self.0.push(Tensor { name: name.into(), shape: shape.to_vec(), kind, make: Box::new(make) });
    }

    fn data(&mut self, name: impl Into<String>, shape: &[usize], kind: u32, bytes: Vec<u8>) {
        self.add(name, shape, kind, move |out| out(&bytes));
    }

    fn rotation(&mut self, name: &str, r: &Rotation) {
        self.data(format!("{name}_rot_sign"), &[r.signs.len()], F32, floats(&r.signs));
        self.data(format!("{name}_rot_q"), &[r.side(), r.side()], F32, floats(&r.q));
    }
}

fn floats(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

const ATTENTION: [(&str, &str); 6] = [
    ("self_attn.q_proj.linear", "attn_q"),
    ("self_attn.k_proj.linear", "attn_k"),
    ("self_attn.v_proj.linear", "attn_v"),
    ("self_attn.o_proj.linear", "attn_output"),
    ("self_attn.o_proj.gate_proj", "attn_gate"),
    ("self_attn.relative_position_bias.linear", "attn_rel"),
];

/// The engine's name of a layer's smaller matrix.
fn side_name(rest: &str) -> Option<String> {
    let fixed = match rest {
        "input_layernorm.weight" => "attn_norm",
        "q_input_layernorm.weight" => "attn_q_inp_norm",
        "k_input_layernorm.weight" => "attn_k_inp_norm",
        "v_input_layernorm.weight" => "attn_v_inp_norm",
        "attention_input.query" => "attn_res_query",
        "mlp_input.query" => "ffn_res_query",
        "post_attention_layernorm.weight" => "ffn_norm",
        "mlp.gate.weight" => "ffn_gate_inp",
        "post_attention_convolution.conv1d.weight" => "attn_post_conv",
        "post_mlp_convolution.conv1d.weight" => "ffn_post_conv",
        "self_attn.q_proj.norm.scale" => "attn_q_clip",
        "self_attn.sink_proj.weight" => "attn_sink_proj",
        "self_attn.relative_position_bias.norm.scale" => "attn_rel_clip",
        "self_attn.relative_position_bias.proj" => "attn_rel_bias",
        "self_attn.k_proj.sconv.conv1d.weight" | "self_attn.k_proj.sconv.static_weight" => "attn_k_conv",
        "self_attn.v_proj.sconv.conv1d.weight" | "self_attn.v_proj.sconv.static_weight" => "attn_v_conv",
        "self_attn.k_proj.sconv.weight_proj.weight" => "attn_k_conv_proj",
        "self_attn.v_proj.sconv.weight_proj.weight" => "attn_v_conv_proj",
        _ => "",
    };
    if !fixed.is_empty() {
        return Some(fixed.into());
    }
    let (who, what) = rest.split_once("_message_gate.")?;
    let who = match who {
        "q" | "k" | "v" => who,
        "mlp" => "ffn",
        _ => return None,
    };
    let what = match what {
        "down_proj.weight" => "down",
        "message_gate_proj.weight" => "gain",
        "forget_gate_proj.weight" => "forget",
        _ => return None,
    };
    Some(format!("loop_{who}_ctrl_{what}"))
}

/// A smaller matrix: its name, shape, type and bytes.
fn side(w: &Weights, name: &str) -> Res<(String, Vec<usize>, u32, Vec<u8>)> {
    let raw = w.read("side", name)?;
    let m = &w.entry("side", name)?.meta[3];
    let mut shape = dims(&m["shape"])?;
    let (to, rest) = match name {
        "embed_tokens.embed_norm.weight" => ("token_embd_norm.weight".to_string(), ""),
        "final_input.query" => ("output_res_query.weight".into(), ""),
        "norm.weight" => ("output_norm.weight".into(), ""),
        "message_input.query" => (String::new(), ""),
        _ => {
            let (layer, rest) = name.strip_prefix("layers.").and_then(|n| n.split_once('.')).ok_or_else(|| format!("{name} is unknown"))?;
            (format!("blk.{layer}.{}.weight", side_name(rest).ok_or_else(|| format!("{name} is unknown"))?), rest)
        }
    };
    let count: usize = shape.iter().product();
    if m["mode"] == "q8_g64" {
        // A scale for 64 values there, for 32 here: each goes in twice.
        let (rows, cols) = (shape[0], shape[1]);
        let (codes, scales) = raw.split_at_checked(count).filter(|(_, s)| s.len() == count / 32).ok_or_else(|| format!("{name} has another size"))?;
        let mut out = Vec::with_capacity(count / 32 * 34);
        for (i, c) in codes.chunks_exact(32).enumerate() {
            out.extend(&scales[i / 2 * 2..][..2]);
            out.extend(c.iter().map(|v| v.wrapping_sub(127)));
        }
        return Ok((to, vec![rows, cols], Q8_0, out));
    }
    let mut v: Vec<f32> = match m["dtype"].as_str() {
        Some("torch.bfloat16") => u16s(&raw).map(|h| f32::from_bits((h as u32) << 16)).collect(),
        Some("torch.float32") => raw.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
        _ => return Err(format!("{name} has an unknown type")),
    };
    if v.len() != count {
        return Err(format!("{name} has another size"));
    }
    if rest.ends_with("conv1d.weight") {
        shape.remove(1);
    } else if rest.ends_with("static_weight") || rest == "self_attn.relative_position_bias.proj" {
        // Turned; the first also from the last row to the first.
        let (rows, cols) = (shape[0], shape[1]);
        let back = rest.ends_with("static_weight");
        v = (0..cols).flat_map(|c| (0..rows).map(move |r| (c, if back { rows - 1 - r } else { r }))).map(|(c, r)| v[r * cols + c]).collect();
        shape = vec![cols, rows];
    }
    Ok((to, shape, F32, floats(&v)))
}

/// Where the tiles of a layer's experts are: rate, place in the file, bytes; in their order.
fn experts(w: &Weights, scope: &str, side: &str, cols: usize) -> Res<Vec<(usize, u64, usize)>> {
    let rates = w.read(scope, &format!("{side}::rates"))?;
    if rates.len() != EXPERTS || rates.iter().any(|r| !(4..=8).contains(r)) {
        return Err(format!("{scope}: unknown rates"));
    }
    let tiles = EMBD * cols / TILE;
    let mut seen = [0u64; 9];
    let mut out = Vec::with_capacity(EXPERTS);
    for r in rates {
        let r = r as usize;
        let size = tiles * 18 * r;
        let e = w.entry(scope, &format!("{side}::p_r{r}"))?;
        let at = seen[r] * size as u64;
        if at + size as u64 > e.len as u64 {
            return Err(format!("{scope}: the experts do not add up"));
        }
        out.push((r, e.at + at, size));
        seen[r] += 1;
    }
    Ok(out)
}

fn plan<'a>(w: &'a Weights, rot: &'a Rotations) -> Res<Plan<'a>> {
    let mut p = Plan::default();
    p.data("nf_table", &[1347], I32, nf_table());

    let head = Vocab::read(w, "head")?;
    let nf = |(rows, cols, bits, group): (usize, usize, usize, usize)| [rows / 32, cols / group, 16 + group * bits];
    p.data("output.nf_q4", &nf((head.n4, EMBD, 4, 128)), I32, pack_nf(&head.q4, &head.s4, (head.n4, EMBD, 4, 128)));
    p.data("output.nf_q3", &nf((head.n3, EMBD, 3, 128)), I32, pack_nf(&head.q3, &head.s3, (head.n3, EMBD, 3, 128)));
    let tail = pack_tiles(&head.tiles, head.rate, head.tail);
    p.data("output.nf_tail", &[tail.len() / 4], I32, tail);
    p.data("output.nf_tail_index", &[2], I32, [0u32, head.rate as u32].iter().flat_map(|n| n.to_le_bytes()).collect());
    p.data("output.nf_tail_scale", &[head.tail], F32, u16s(&head.alpha).flat_map(|a| (half(a) / SCALE).to_le_bytes()).collect());
    p.data("output.nf_tail_codebook", &[1024], I32, w.read("lut", "vocab_lut_i8")?);
    p.data("output.rest", &[head.rest.len() / 2 / EMBD, EMBD], F32, u16s(&head.rest).flat_map(|h| ((h as u32) << 16).to_le_bytes()).collect());
    p.data("output.nf_pos", &[VOCAB], I32, head.rows.iter().flat_map(|r| r.to_le_bytes()).collect());
    p.rotation("output.nf", &rot.head);
    drop(head);
    p.add("token_embd.weight", &[VOCAB, EMBD], Q8_0, move |out| embeddings(w, &rot.embed, out));

    for (scope, name) in &w.order {
        if scope != "side" {
            continue;
        }
        let (to, shape, kind, bytes) = side(w, name)?;
        if name == "message_input.query" {
            // One for each layer of the loop.
            for (i, b) in bytes.chunks_exact(bytes.len() / shape[0]).enumerate() {
                p.data(format!("blk.{}.loop_msg_query.weight", 6 + i), &shape[1..], kind, b.to_vec());
            }
        } else {
            p.data(to, &shape, kind, bytes);
        }
    }

    let bias = w.read("bias", "e_score_correction_bias")?;
    if bias.len() != LAYERS * EXPERTS * 4 {
        return Err("the experts' bias has another size".into());
    }
    for (i, rot) in rot.layers.iter().enumerate() {
        p.data(format!("blk.{i}.exp_probs_b.bias"), &[EXPERTS], F32, bias[i * EXPERTS * 4..][..EXPERTS * 4].to_vec());
        for (from, to) in ATTENTION {
            let scope = format!("L{i}.{from}");
            let shape = w.shape(&scope, "shape")?;
            let bits = w.number(&scope, "bits")?;
            let group = w.number(&scope, "gsize")?;
            let (rows, cols) = (shape[0], shape[1]);
            if ![64, 128].contains(&group) || !(3..=5).contains(&bits) || w.entry(&scope, "q")?.len != rows * cols * bits / 8 || w.entry(&scope, "sc")?.len != rows * cols / group * 2 {
                return Err(format!("{scope}: an unknown layout"));
            }
            let at = scope.clone();
            p.add(format!("blk.{i}.{to}.nf_data"), &nf((rows, cols, bits, group)), I32, move |out| out(&pack_nf(&w.read(&at, "q")?, &w.read(&at, "sc")?, (rows, cols, bits, group))));
            // The others share the one of `attn_q`.
            match to {
                "attn_q" => p.rotation(&format!("blk.{i}.{to}.nf"), &rot[2]),
                "attn_output" => p.rotation(&format!("blk.{i}.{to}.nf"), &rot[3]),
                _ => {}
            }
            for (part, name) in [("eora_A", "corr_a"), ("eora_B", "corr_b")] {
                if w.entry(&scope, part).is_ok() {
                    let shape = w.shape(&scope, part)?;
                    if w.entry(&scope, part)?.len != shape.iter().product::<usize>() * 2 {
                        return Err(format!("{scope}: a correction of an unknown type"));
                    }
                    p.data(format!("blk.{i}.{to}.{name}"), &shape, F16, w.read(&scope, part)?);
                }
            }
        }
        for (side, name, cols, rot) in [("gu", "ffn_gate_up_exps", EMBD, &rot[0]), ("dn", "ffn_down_exps", FF, &rot[1])] {
            let scope = format!("L{i:02}");
            let all = experts(w, &scope, side, cols)?;
            let mut index = Vec::with_capacity(EXPERTS * 8);
            let mut first = 0u32;
            for (rate, _, _) in &all {
                index.extend(first.to_le_bytes());
                index.extend((*rate as u32).to_le_bytes());
                first += (tile_words(*rate) * EMBD * cols / TILE) as u32;
            }
            p.add(format!("blk.{i}.{name}.tb_data"), &[first as usize], I32, move |out| {
                let mut b = Vec::new();
                for (rate, at, len) in &all {
                    b.resize(*len, 0);
                    w.file.read_exact_at(&mut b, *at).map_err(text)?;
                    out(&pack_tiles(&b, *rate, EMBD))?;
                }
                Ok(())
            });
            p.data(format!("blk.{i}.{name}.tb_index"), &[EXPERTS, 2], I32, index);
            let alpha = w.read(&scope, &format!("{side}::alpha"))?;
            p.data(format!("blk.{i}.{name}.tb_scale"), &[EXPERTS, EMBD], F32, u16s(&alpha).flat_map(|a| (half(a) / SCALE).to_le_bytes()).collect());
            p.rotation(&format!("blk.{i}.{name}.tb"), rot);
        }
    }
    p.data("trellis_codebook", &[1024], I32, w.read("lut", "exp_lut_i8")?);
    Ok(p)
}

/// The embeddings in 8 bits, on every processor at once.
fn embeddings(w: &Weights, rot: &Rotation, out: Sink) -> Res<()> {
    let v = Vocab::read(w, "embed")?;
    let lut = w.read("lut", "vocab_lut_i8")?;
    if lut.len() != 4096 {
        return Err("the codebook has another size".into());
    }
    const ROW: usize = EMBD / 32 * 34;
    const EACH: usize = 1024;
    let jobs = std::thread::available_parallelism().map_or(1, |n| n.get()).min(16);
    let mut buf = vec![0u8; ROW * EACH * jobs];
    for from in (0..VOCAB).step_by(EACH * jobs) {
        let n = (VOCAB - from).min(EACH * jobs);
        std::thread::scope(|s| {
            for (k, part) in buf[..n * ROW].chunks_mut(EACH * ROW).enumerate() {
                let (v, lut) = (&v, &lut);
                s.spawn(move || {
                    let (mut row, mut tmp) = (vec![0f32; EMBD], Vec::new());
                    for (i, o) in part.chunks_exact_mut(ROW).enumerate() {
                        v.row(from + k * EACH + i, lut, rot, &mut row, &mut tmp);
                        q8(&row, o);
                    }
                });
            }
        });
        out(&buf[..n * ROW])?;
    }
    Ok(())
}

/// Writes `out` from the weights and the tokenizer and gives its SHA-256. `tell` hears how far
/// it is (0 to 1). `stop` ends it with an empty reason; what it wrote stays for the caller.
pub fn convert(weights: &Path, tokenizer: &Path, out: &Path, tell: &mut dyn FnMut(f32), stop: &dyn Fn() -> bool) -> Res<String> {
    let w = Weights::open(weights)?;
    let rot = rotations();
    let keys = keys(&std::fs::read(tokenizer).map_err(text)?)?;
    let plan = plan(&w, &rot)?.0;

    let mut head = Vec::from(*b"GGUF");
    head.extend(3u32.to_le_bytes());
    head.extend((plan.len() as u64).to_le_bytes());
    head.extend(keys.count.to_le_bytes());
    head.extend(keys.bytes);
    let mut at = 0u64;
    for t in &plan {
        put_str(&mut head, &t.name);
        head.extend((t.shape.len() as u32).to_le_bytes());
        t.shape.iter().rev().for_each(|d| head.extend((*d as u64).to_le_bytes()));
        head.extend(t.kind.to_le_bytes());
        head.extend(at.to_le_bytes());
        at += t.bytes().next_multiple_of(ALIGN);
    }
    head.resize(head.len().next_multiple_of(ALIGN as usize), 0);

    let mut file = BufWriter::with_capacity(1 << 20, File::create(out).map_err(text)?);
    let mut hash = Sha256::new();
    let mut done = 0u64;
    let mut write = |b: &[u8]| -> Res<()> {
        if stop() {
            return Err(String::new());
        }
        hash.update(b);
        file.write_all(b).map_err(text)?;
        done += b.len() as u64;
        tell((done as f64 / (at + head.len() as u64) as f64) as f32);
        Ok(())
    };
    write(&head)?;
    for t in &plan {
        let mut n = 0u64;
        (t.make)(&mut |b| {
            n += b.len() as u64;
            write(b)
        })?;
        if n != t.bytes() {
            return Err(format!("{}: {n} bytes, not {}", t.name, t.bytes()));
        }
        write(&[0u8; ALIGN as usize][..(n.next_multiple_of(ALIGN) - n) as usize])?;
    }
    file.into_inner().map_err(text)?.sync_all().map_err(text)?;
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_go_both_ways() {
        for h in 0..=u16::MAX {
            let f = half(h);
            if f.is_finite() {
                assert_eq!(to_half(f), h, "{f}");
            }
        }
        // Between two halves: the nearest, the even one from the middle.
        let (one, next) = (0x3c00u16, 0x3c01u16);
        let mid = (half(one) + half(next)) / 2.0;
        assert_eq!((to_half(mid), to_half(mid.next_up()), to_half(half(next).next_up())), (one, next, next));
        assert_eq!((to_half(1e-9), to_half(1e9)), (0, 0x7c00));
    }

    #[test]
    fn a_rotation_keeps_lengths_and_comes_back() {
        let r = rotations();
        assert_eq!(r.layers.len(), LAYERS);
        for rot in r.layers.iter().flatten().chain([&r.head, &r.embed]) {
            let n = rot.signs.len();
            let mut row: Vec<f32> = (0..n).map(|i| (i % 7) as f32 - 3.0).collect();
            let long = |v: &[f32]| v.iter().map(|x| (*x as f64).powi(2)).sum::<f64>().sqrt();
            let before = long(&row);
            rot.undo(&mut row, &mut Vec::new());
            assert!((long(&row) - before).abs() < before * 1e-4);
        }
    }

    #[test]
    fn tiles_of_an_odd_rate_get_their_last_bits_in_front() {
        // 32 rows of one tile, each filled with its number; the first two bytes and the last tell apart.
        let size = 18 * 5;
        let tiles: Vec<u8> = (0..32u8).flat_map(|r| (0..size).map(move |i| if i == 0 { 0xa0 } else if i == size - 1 { 0xb0 } else { r })).collect();
        let out = pack_tiles(&tiles, 5, 32);
        assert_eq!(out.len(), tile_words(5) * 4 * 32);
        // The first word of row 3: its last two bytes, then its first two, the first on top.
        assert_eq!(out[3 * 4..4 * 4], [3, 0xa0, 0xb0, 3]);
    }

    /// The whole conversion on the real files, which are not in the repository:
    /// `NEUTRINO_WEIGHTS`, `NEUTRINO_TOKENIZER`, `NEUTRINO_OUT`.
    #[test]
    #[ignore]
    fn the_real_weights() {
        let at = |k: &str| std::path::PathBuf::from(std::env::var(k).unwrap());
        let sha = convert(&at("NEUTRINO_WEIGHTS"), &at("NEUTRINO_TOKENIZER"), &at("NEUTRINO_OUT"), &mut |_| {}, &|| false).unwrap();
        println!("{sha}");
    }
}
