//! The text of a [`super::CodeView`]: lines kept in chunks of a few KB, so a
//! file of several MB loads in one pass and an edit touches one chunk.
//!
//! Every chunk but the last ends with a newline, so a line never spans two
//! chunks. A chunk counts its newlines when it is made; where each of its lines
//! starts is worked out the first time one of them is asked for (lazy line
//! indexing), and dropped when the chunk changes. Where each chunk starts (line
//! and byte) is a prefix table brought up to date after every edit, from the
//! edited chunk on: about a thousand additions for a 5 MB file.
//!
//! Positions are [`Pos`] (line index and byte offset in the line) or byte
//! offsets in the whole text; the text always uses `\n`.

use std::cell::OnceCell;

/// A place in the text: line index and byte offset in that line.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Hash)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub const fn new(line: usize, col: usize) -> Pos {
        Pos { line, col }
    }
}

/// Bytes a chunk aims at; a line longer than that makes a longer chunk.
const TARGET: usize = 4096;

#[derive(Debug)]
struct Chunk {
    text: String,
    /// Newlines in `text`.
    nl: usize,
    /// The longest line, in bytes.
    longest: usize,
    /// Where each line starts (newline count + 1 entries), made on first use.
    starts: OnceCell<Vec<u32>>,
}

impl Chunk {
    fn new(text: String) -> Chunk {
        let (nl, longest) = scan(&text);
        Chunk { text, nl, longest, starts: OnceCell::new() }
    }

    fn starts(&self) -> &[u32] {
        self.starts.get_or_init(|| {
            let mut v = Vec::with_capacity(self.nl + 1);
            v.push(0);
            v.extend(self.text.bytes().enumerate().filter(|&(_, b)| b == b'\n').map(|(i, _)| i as u32 + 1));
            v
        })
    }
}

/// Newline count and longest line (bytes) of `s`, in one pass.
fn scan(s: &str) -> (usize, usize) {
    let (mut nl, mut longest, mut last) = (0, 0, 0);
    for (i, b) in s.bytes().enumerate() {
        if b == b'\n' {
            nl += 1;
            longest = longest.max(i - last);
            last = i + 1;
        }
    }
    (nl, longest.max(s.len() - last))
}

/// Cuts `s` into chunks of about [`TARGET`] bytes, each ending after a newline
/// (the last one excepted).
fn split(s: &str, out: &mut Vec<Chunk>) {
    let mut at = 0;
    while at < s.len() {
        let end = if s.len() - at <= TARGET * 3 / 2 {
            s.len()
        } else {
            let from = (at + TARGET).min(s.len());
            // `from` may fall inside a character: look for the newline byte-wise.
            match s.as_bytes()[from..].iter().position(|&b| b == b'\n') {
                Some(p) => from + p + 1,
                None => s.len(),
            }
        };
        out.push(Chunk::new(s[at..end].to_string()));
        at = end;
    }
}

/// The text, as chunks of lines.
#[derive(Debug)]
pub struct Buffer {
    chunks: Vec<Chunk>,
    /// First line and first byte of each chunk.
    first_line: Vec<usize>,
    first_byte: Vec<usize>,
    lines: usize,
    len: usize,
}

impl Default for Buffer {
    fn default() -> Buffer {
        Buffer::new("")
    }
}

impl Buffer {
    /// A buffer holding `s` (`\n` line ends).
    pub fn new(s: &str) -> Buffer {
        let mut chunks = Vec::with_capacity(s.len() / TARGET + 1);
        split(s, &mut chunks);
        if chunks.is_empty() {
            chunks.push(Chunk::new(String::new()));
        }
        let mut b = Buffer { chunks, first_line: Vec::new(), first_byte: Vec::new(), lines: 0, len: 0 };
        b.reindex(0);
        b
    }

    /// Lines held by chunk `c` (the last one holds the line after its last newline).
    fn lines_in(&self, c: usize) -> usize {
        self.chunks[c].nl + usize::from(c + 1 == self.chunks.len())
    }

    /// Brings the prefix table up to date from chunk `from` on.
    fn reindex(&mut self, from: usize) {
        let n = self.chunks.len();
        self.first_line.resize(n, 0);
        self.first_byte.resize(n, 0);
        let (mut line, mut byte) = if from == 0 { (0, 0) } else { (self.first_line[from - 1] + self.lines_in(from - 1), self.first_byte[from - 1] + self.chunks[from - 1].text.len()) };
        for c in from..n {
            self.first_line[c] = line;
            self.first_byte[c] = byte;
            line += self.lines_in(c);
            byte += self.chunks[c].text.len();
        }
        self.lines = line;
        self.len = byte;
    }

    /// The chunk holding line `line` (clamped to the last line).
    fn chunk_of_line(&self, line: usize) -> usize {
        let line = line.min(self.lines - 1);
        self.first_line.partition_point(|&f| f <= line) - 1
    }

    /// The number of lines (at least one).
    pub fn line_count(&self) -> usize {
        self.lines
    }

    /// The length in bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The longest line, in bytes (for the horizontal scroll range).
    pub fn longest(&self) -> usize {
        self.chunks.iter().map(|c| c.longest).max().unwrap_or(0)
    }

    /// Chunk, and the byte range of line `line` inside it (without its newline).
    fn locate(&self, line: usize) -> (usize, usize, usize) {
        let c = self.chunk_of_line(line);
        let k = line.min(self.lines - 1) - self.first_line[c];
        let ch = &self.chunks[c];
        let st = ch.starts();
        let a = st[k] as usize;
        let b = if k + 1 < st.len() { st[k + 1] as usize - 1 } else { ch.text.len() };
        (c, a, b)
    }

    /// Line `i` without its newline (the last line when `i` is past the end).
    pub fn line(&self, i: usize) -> &str {
        let (c, a, b) = self.locate(i);
        &self.chunks[c].text[a..b]
    }

    /// The length of line `i` in bytes.
    pub fn line_len(&self, i: usize) -> usize {
        let (_, a, b) = self.locate(i);
        b - a
    }

    /// The byte offset of `p` in the whole text.
    pub fn offset(&self, p: Pos) -> usize {
        let (c, a, b) = self.locate(p.line);
        self.first_byte[c] + a + p.col.min(b - a)
    }

    /// The position of byte offset `off` (clamped to the end).
    pub fn pos_of(&self, off: usize) -> Pos {
        let off = off.min(self.len);
        let c = self.first_byte.partition_point(|&f| f <= off) - 1;
        // Only the last chunk can be empty: it holds the last line, empty.
        if self.chunks[c].text.is_empty() {
            return Pos { line: self.first_line[c], col: 0 };
        }
        let local = off - self.first_byte[c];
        let st = self.chunks[c].starts();
        let k = (st.partition_point(|&s| s as usize <= local) - 1).min(self.lines_in(c).saturating_sub(1));
        Pos { line: self.first_line[c] + k, col: local - st[k] as usize }
    }

    /// The last position.
    pub fn end(&self) -> Pos {
        let last = self.lines - 1;
        Pos { line: last, col: self.line_len(last) }
    }

    /// `p` moved into the text: a line that exists, a column on a character
    /// boundary at most the line's length.
    pub fn clamp(&self, p: Pos) -> Pos {
        let line = p.line.min(self.lines - 1);
        let s = self.line(line);
        let mut col = p.col.min(s.len());
        while !s.is_char_boundary(col) {
            col -= 1;
        }
        Pos { line, col }
    }

    /// The text between byte offsets `a` and `b`.
    pub fn slice(&self, a: usize, b: usize) -> String {
        let (a, b) = (a.min(self.len), b.min(self.len));
        let mut out = String::with_capacity(b.saturating_sub(a));
        if a >= b {
            return out;
        }
        for (base, s) in self.chunks() {
            let end = base + s.len();
            if end <= a {
                continue;
            }
            if base >= b {
                break;
            }
            out.push_str(&s[a.max(base) - base..b.min(end) - base]);
        }
        out
    }

    /// The whole text.
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.len);
        for c in &self.chunks {
            out.push_str(&c.text);
        }
        out
    }

    /// The chunks in order with the byte offset each starts at. Every chunk but
    /// the last ends with a newline, so a match that does not cross a line is
    /// found inside one chunk.
    pub fn chunks(&self) -> impl Iterator<Item = (usize, &str)> {
        self.first_byte.iter().copied().zip(self.chunks.iter().map(|c| c.text.as_str()))
    }

    /// Replaces the text from `a` to `b` (`a` <= `b`, both in the text) with `s`
    /// and returns the position after the inserted text.
    pub fn replace(&mut self, a: Pos, b: Pos, s: &str) -> Pos {
        let (a, b) = (self.clamp(a), self.clamp(b));
        let (a, b) = if b < a { (b, a) } else { (a, b) };
        let (ca, la, _) = self.locate(a.line);
        let (cb, lb, _) = self.locate(b.line);
        let (oa, ob) = (la + a.col, lb + b.col);
        let end = match s.rfind('\n') {
            Some(i) => Pos { line: a.line + s.bytes().filter(|&c| c == b'\n').count(), col: s.len() - i - 1 },
            None => Pos { line: a.line, col: a.col + s.len() },
        };
        if ca == cb && self.chunks[ca].text.len() - (ob - oa) + s.len() <= TARGET * 2 {
            // Inside one chunk that stays small: edit it in place.
            let ch = &mut self.chunks[ca];
            ch.text.replace_range(oa..ob, s);
            let (nl, longest) = scan(&ch.text);
            ch.nl = nl;
            ch.longest = longest;
            ch.starts = OnceCell::new();
        } else {
            let mut joined = String::with_capacity(oa + s.len() + self.chunks[cb].text.len() - ob);
            joined.push_str(&self.chunks[ca].text[..oa]);
            joined.push_str(s);
            joined.push_str(&self.chunks[cb].text[ob..]);
            let mut fresh = Vec::new();
            split(&joined, &mut fresh);
            if fresh.is_empty() && self.chunks.len() == cb - ca + 1 {
                fresh.push(Chunk::new(String::new()));
            }
            self.chunks.splice(ca..=cb, fresh);
        }
        self.reindex(ca);
        end
    }

    /// Replaces the whole text.
    pub fn set(&mut self, s: &str) {
        *self = Buffer::new(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(b: &Buffer, text: &str) {
        assert_eq!(b.text(), text);
        assert_eq!(b.len(), text.len());
        let lines: Vec<&str> = text.split('\n').collect();
        assert_eq!(b.line_count(), lines.len());
        let mut off = 0;
        for (i, l) in lines.iter().enumerate() {
            assert_eq!(b.line(i), *l, "line {i}");
            assert_eq!(b.offset(Pos::new(i, 0)), off);
            assert_eq!(b.pos_of(off), Pos::new(i, 0), "offset {off}");
            assert_eq!(b.pos_of(off + l.len()), Pos::new(i, l.len()));
            off += l.len() + 1;
        }
        assert_eq!(b.longest(), lines.iter().map(|l| l.len()).max().unwrap());
        for (base, s) in b.chunks().collect::<Vec<_>>().split_last().unwrap().1 {
            assert!(s.ends_with('\n'), "chunk at {base} ends with a newline");
        }
    }

    #[test]
    fn small_texts() {
        for t in ["", "a", "a\n", "\n", "\n\n", "ab\ncd", "ab\ncd\n"] {
            check(&Buffer::new(t), t);
        }
        let b = Buffer::new("héllo\nwörld");
        assert_eq!(b.clamp(Pos::new(0, 2)), Pos::new(0, 1));
        assert_eq!(b.clamp(Pos::new(9, 99)), Pos::new(1, 6));
        assert_eq!(b.end(), Pos::new(1, 6));
        assert_eq!(b.slice(3, 10), "llo\nw\u{f6}");
    }

    fn big(lines: usize) -> String {
        (0..lines).map(|i| format!("line {i} {}", "x".repeat(i % 50))).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn big_text_is_chunked_and_indexed() {
        let t = big(5000);
        let b = Buffer::new(&t);
        assert!(b.chunks.len() > 20);
        check(&b, &t);
        assert_eq!(b.slice(10, 4000), t[10..4000]);
    }

    #[test]
    fn edits_match_a_string() {
        let mut t = big(3000);
        let mut b = Buffer::new(&t);
        // A deterministic mix: typing, deleting across chunks, pasting lines.
        let mut seed = 7u64;
        let mut rnd = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as usize) % n.max(1)
        };
        for step in 0..400 {
            let a = rnd(t.len() + 1);
            let span = match step % 4 {
                0 => 0,
                1 => rnd(20),
                2 => rnd(9000),
                _ => rnd(200),
            };
            let bo = (a + span).min(t.len());
            let ins = match step % 5 {
                0 => "x".to_string(),
                1 => String::new(),
                2 => "new\nlines\n".repeat(rnd(400)),
                3 => "\n".to_string(),
                _ => "é".to_string(),
            };
            let (pa, pb) = (b.pos_of(a), b.pos_of(bo));
            assert_eq!(b.offset(pa), a);
            let end = b.replace(pa, pb, &ins);
            t.replace_range(a..bo, &ins);
            assert_eq!(b.offset(end), a + ins.len(), "step {step}");
            assert_eq!(b.len(), t.len());
        }
        check(&b, &t);
        // Everything deleted.
        let end = b.end();
        b.replace(Pos::default(), end, "");
        check(&b, "");
    }

    #[test]
    fn one_huge_line() {
        let t = "y".repeat(50_000);
        let mut b = Buffer::new(&t);
        assert_eq!(b.line_count(), 1);
        b.replace(Pos::new(0, 25_000), Pos::new(0, 25_000), "\n");
        assert_eq!(b.line_count(), 2);
        assert_eq!(b.line_len(1), 25_000);
    }
}
