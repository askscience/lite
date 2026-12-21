//! Text operations on an opened book: search, finding a quote, excerpts and
//! the passages the assistant reads. Offsets are in characters of a
//! chapter's flat text ([`crate::book::ChapterText::flat`]), the same unit
//! the window counts in.

use serde_json::{json, Value as Json};

use crate::book::{ChapterText, Loaded};
use crate::html::collapse;

fn fold_char(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' | 'À' | 'Á' | 'Â' | 'Ä' => 'a',
        'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        '\u{2019}' | '\u{2018}' => '\'',
        '\u{201c}' | '\u{201d}' => '"',
        '\u{a0}' => ' ',
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

/// Folded characters of a text (one per original character, so indexes match).
fn folded(s: &str) -> Vec<char> {
    s.chars().map(fold_char).collect()
}

fn find_all(hay: &[char], needle: &[char]) -> Vec<usize> {
    let mut out = Vec::new();
    if needle.is_empty() || needle.len() > hay.len() {
        return out;
    }
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if hay[i..i + needle.len()] == *needle {
            out.push(i);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    out
}

fn slice(chars: &[char], from: usize, to: usize) -> String {
    chars[from.min(chars.len())..to.min(chars.len())].iter().collect()
}

/// A short passage around `[start, end)`: before, the match, after.
pub fn snippet(text: &ChapterText, start: usize, end: usize, radius: usize) -> (String, String, String) {
    let chars: Vec<char> = text.flat.chars().collect();
    let a = start.saturating_sub(radius);
    let b = (end + radius).min(chars.len());
    let (raw_before, raw_after) = (slice(&chars, a, start), slice(&chars, end, b));
    let mut before = collapse(&raw_before);
    let mut after = collapse(&raw_after);
    // The spaces next to the match stay: "the keeper climbed", not "thekeeperclimbed".
    if !before.is_empty() && raw_before.ends_with(char::is_whitespace) {
        before.push(' ');
    }
    if !after.is_empty() && raw_after.starts_with(char::is_whitespace) {
        after.insert(0, ' ');
    }
    if a > 0 {
        before = format!("…{before}");
    }
    if b < chars.len() {
        after.push('…');
    }
    (before, collapse(&slice(&chars, start, end)), after)
}

/// Every match of `query` in the book: chapter, character offset, the
/// occurrence number inside the chapter and a passage.
pub fn search(loaded: &Loaded, book_id: &str, query: &str, limit: usize) -> Vec<Json> {
    let needle = folded(query.trim());
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (ci, t) in loaded.texts(book_id).iter().enumerate() {
        let hay = folded(&t.flat);
        for (n, pos) in find_all(&hay, &needle).into_iter().enumerate() {
            if out.len() >= limit {
                return out;
            }
            let (before, hit, after) = snippet(t, pos, pos + needle.len(), 60);
            out.push(json!({
                "chapter": ci,
                "chapter_title": loaded.book.chapters.get(ci).map(|c| c.title.clone()).unwrap_or_default(),
                "offset": pos,
                "length": needle.len(),
                "occurrence": n,
                "location": format!("{ci}:{pos}"),
                "before": before,
                "match": hit,
                "after": after,
            }));
        }
    }
    out
}

/// Where a quote is: `(chapter, start, end)`. Looks in `prefer` first, then
/// everywhere. Whitespace differences are tolerated by matching on the
/// first 120 folded characters and extending to the quote's length.
pub fn find_quote(loaded: &Loaded, book_id: &str, quote: &str, prefer: Option<usize>) -> Option<(usize, usize, usize)> {
    let q = collapse(quote);
    if q.is_empty() {
        return None;
    }
    let needle = folded(&q);
    let texts = loaded.texts(book_id);
    let mut order: Vec<usize> = (0..texts.len()).collect();
    if let Some(p) = prefer.filter(|p| *p < texts.len()) {
        order.retain(|i| *i != p);
        order.insert(0, p);
    }
    for ci in order {
        let flat: Vec<char> = texts[ci].flat.chars().collect();
        // Normalise whitespace while keeping a map back to original indexes.
        let mut norm = Vec::with_capacity(flat.len());
        let mut map = Vec::with_capacity(flat.len());
        let mut last_space = true;
        for (i, c) in flat.iter().enumerate() {
            let f = fold_char(*c);
            if f.is_whitespace() {
                if !last_space {
                    norm.push(' ');
                    map.push(i);
                }
                last_space = true;
            } else {
                norm.push(f);
                map.push(i);
                last_space = false;
            }
        }
        if let Some(pos) = find_all(&norm, &needle).first() {
            let start = map[*pos];
            let end = map.get(pos + needle.len() - 1).map(|e| e + 1).unwrap_or(flat.len());
            return Some((ci, start, end));
        }
    }
    None
}

/// The first `n` characters of a chapter from `offset`, collapsed (a
/// bookmark's excerpt).
pub fn excerpt_at(text: &ChapterText, offset: usize, n: usize) -> String {
    let s: String = text.flat.chars().skip(offset).take(n * 2).collect();
    let c = collapse(&s);
    if c.chars().count() > n {
        format!("{}…", c.chars().take(n).collect::<String>().trim_end())
    } else {
        c
    }
}

/// Readable text of a chapter starting near the flat offset `offset`: the
/// readable text is searched for the flat text's words at that offset.
pub fn readable_from(text: &ChapterText, offset: usize) -> String {
    if offset == 0 {
        return text.readable.clone();
    }
    let probe = collapse(&text.flat.chars().skip(offset).take(120).collect::<String>());
    let words: Vec<&str> = probe.split_whitespace().take(5).collect();
    if words.is_empty() {
        return String::new();
    }
    let mut from = 0;
    while let Some(p) = text.readable[from..].find(words[0]) {
        let at = from + p;
        let tail: Vec<&str> = text.readable[at..].split_whitespace().take(words.len()).collect();
        if tail == words {
            return text.readable[at..].to_string();
        }
        from = at + words[0].len();
    }
    // Fallback: the same proportion of the readable text.
    let frac = offset as f64 / text.len.max(1) as f64;
    let chars: Vec<char> = text.readable.chars().collect();
    let start = ((chars.len() as f64) * frac) as usize;
    chars[start.min(chars.len())..].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book;

    #[test]
    fn search_quote_and_excerpts() {
        let dir = tempfile::tempdir().unwrap();
        let p = book::tests::sample_epub(dir.path(), "s.epub");
        let l = book::load(&p).unwrap();
        let hits = search(&l, "id", "NIGHT", 10);
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!(hits[0]["chapter"], 0);
        assert_eq!(hits[1]["chapter"], 1);
        assert_eq!(hits[1]["match"], "night");
        let t = &l.texts("id")[1];
        let off = hits[1]["offset"].as_u64().unwrap() as usize;
        assert_eq!(t.flat.chars().skip(off).take(5).collect::<String>(), "night");
        let (c, s, e) = find_quote(&l, "id", "The  storm\nwent on", None).unwrap();
        assert_eq!(c, 1);
        assert_eq!(t.flat.chars().skip(s).take(e - s).collect::<String>(), "The storm went on");
        assert!(find_quote(&l, "id", "not in the book", Some(0)).is_none());
        assert_eq!(excerpt_at(t, s, 9), "The storm…");
        assert!(readable_from(t, s).starts_with("The storm went on."), "{}", readable_from(t, s));
    }
}
