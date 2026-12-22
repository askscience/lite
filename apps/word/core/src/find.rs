//! Find and replace in a document's text, paragraph by paragraph.
//!
//! The search runs on what a paragraph reads as: note and comment markers
//! (`extras.rs`) are skipped, so a word that a comment starts in the middle
//! of is still found, and replacing it keeps the markers. Pictures and other
//! inline objects are never matched across. Replacing keeps the formatting of
//! the first character replaced.

use std::ops::Range;

use wordcraft_doc::para::OBJ;
use wordcraft_doc::{Document, Paragraph};

use crate::extras::{self, Mark};

/// What to look for.
#[derive(Clone, Copy, Debug)]
pub struct Query<'a> {
    pub needle: &'a str,
    pub match_case: bool,
    pub whole_word: bool,
}

impl<'a> Query<'a> {
    pub fn new(needle: &'a str) -> Self {
        Query { needle, match_case: false, whole_word: false }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn same(a: char, b: char, match_case: bool) -> bool {
    a == b || (!match_case && a.to_lowercase().eq(b.to_lowercase()))
}

/// The length in `hay` (bytes) of a match of `needle` starting at byte `i`.
fn match_at(hay: &str, i: usize, needle: &str, match_case: bool) -> Option<usize> {
    let mut h = hay[i..].char_indices();
    let mut end = 0;
    for n in needle.chars() {
        let (at, c) = h.next()?;
        if !same(c, n, match_case) {
            return None;
        }
        end = at + c.len_utf8();
    }
    Some(end)
}

/// Every non-overlapping match of `q` in `hay`, as byte ranges. No
/// allocation per character (unlike collecting `char_indices`).
pub fn find_all(hay: &str, q: &Query) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if q.needle.is_empty() || hay.len() < q.needle.chars().count() {
        return out;
    }
    let first = q.needle.chars().next().unwrap_or(' ');
    let mut i = 0;
    while i < hay.len() {
        let c = match hay[i..].chars().next() {
            Some(c) => c,
            None => break,
        };
        if same(c, first, q.match_case) {
            if let Some(len) = match_at(hay, i, q.needle, q.match_case) {
                let end = i + len;
                let ok = !q.whole_word
                    || (hay[..i].chars().next_back().is_none_or(|b| !is_word(b)) && hay[end..].chars().next().is_none_or(|a| !is_word(a)));
                if ok {
                    out.push(i..end);
                    i = end;
                    continue;
                }
            }
        }
        i += c.len_utf8();
    }
    out
}

/// The first match of `needle` in `hay`, case-insensitive.
pub fn find_ci(hay: &str, needle: &str) -> Option<Range<usize>> {
    let q = Query::new(needle);
    // Only the first is needed: stop early.
    if needle.is_empty() {
        return None;
    }
    let first = needle.chars().next()?;
    let mut i = 0;
    while i < hay.len() {
        let c = hay[i..].chars().next()?;
        if same(c, first, q.match_case) {
            if let Some(len) = match_at(hay, i, needle, false) {
                return Some(i..i + len);
            }
        }
        i += c.len_utf8();
    }
    None
}

/// A paragraph's text as it reads: markers out, objects as U+FFFC; with a
/// map from each visible byte to its byte in the stored text.
fn visible(p: &Paragraph) -> (String, Vec<usize>) {
    let mut vis = String::with_capacity(p.text.len());
    let mut map = Vec::with_capacity(p.text.len());
    let ms = extras::marks(&p.text);
    let mut skip = ms.iter().map(|(r, _)| r.clone()).peekable();
    let mut i = 0;
    while i < p.text.len() {
        if let Some(r) = skip.peek() {
            if r.start == i {
                i = r.end;
                skip.next();
                continue;
            }
        }
        let Some(c) = p.text[i..].chars().next() else { break };
        let c2 = if c == extras::OPEN || c == extras::CLOSE { None } else { Some(c) };
        if let Some(c2) = c2 {
            let shown = if c2 == OBJ { '\u{FFFC}' } else { c2 };
            for _ in 0..shown.len_utf8() {
                map.push(i);
            }
            vis.push(shown);
        }
        i += c.len_utf8();
    }
    map.push(p.text.len());
    (vis, map)
}

/// Replace up to `limit` matches in one paragraph; returns how many.
fn replace_in_para(p: &mut Paragraph, q: &Query, with: &str, limit: usize) -> usize {
    if limit == 0 {
        return 0;
    }
    let (vis, map) = visible(p);
    let found: Vec<Range<usize>> = find_all(&vis, q).into_iter().take(limit).collect();
    let n = found.len();
    for r in found.into_iter().rev() {
        let a = map[r.start];
        let last = r.end - 1;
        let b = map[last] + p.text[map[last]..].chars().next().map(char::len_utf8).unwrap_or(1);
        // Markers inside the match stay, after the new text.
        let kept: String = extras::marks(&p.text[a..b]).into_iter().map(|(_, m): (Range<usize>, Mark)| m.token()).collect();
        let props = p.props_of_char(a).clone();
        if p.delete(a, b).is_err() {
            continue;
        }
        let ins = format!("{with}{kept}");
        let _ = p.insert_text(a, &ins, &props);
    }
    n
}

/// Replace matches of `q` with `with` in the body (tables included), at most
/// `limit` of them (`None`: all). Returns how many were replaced.
pub fn replace_in_doc(doc: &mut Document, q: &Query, with: &str, limit: Option<usize>) -> usize {
    let mut left = limit.unwrap_or(usize::MAX);
    let mut total = 0;
    extras::each_para_mut(&mut doc.body, &mut |p| {
        if left == 0 {
            return;
        }
        let n = replace_in_para(p, q, with, left);
        left -= n;
        total += n;
    });
    total
}

/// Put `before` just before and `after` just after the first match of `q`
/// (marker tokens: a comment's range, a note's reference). False when
/// nothing matches.
pub fn wrap_first(doc: &mut Document, q: &Query, before: &str, after: &str) -> bool {
    let mut done = false;
    extras::each_para_mut(&mut doc.body, &mut |p| {
        if done {
            return;
        }
        let (vis, map) = visible(p);
        let Some(r) = find_all(&vis, q).into_iter().next() else { return };
        let a = map[r.start];
        let last = r.end - 1;
        let b = map[last] + p.text[map[last]..].chars().next().map(char::len_utf8).unwrap_or(1);
        let pb = p.props_of_char(map[last]).clone();
        let pa = p.props_of_char(a).clone();
        if !after.is_empty() {
            let _ = p.insert_text(b, after, &pb);
        }
        if !before.is_empty() {
            let _ = p.insert_text(a, before, &pa);
        }
        done = true;
    });
    done
}

/// Matches of `q` in the body: how many, and up to `max` of them in context
/// (a few words either side).
pub fn find_in_doc(doc: &Document, q: &Query, max: usize) -> (usize, Vec<String>) {
    let mut count = 0;
    let mut snippets = Vec::new();
    extras::each_para(&doc.body, &mut |p| {
        let (vis, _) = visible(p);
        for r in find_all(&vis, q) {
            count += 1;
            if snippets.len() < max {
                snippets.push(context(&vis, r));
            }
        }
    });
    (count, snippets)
}

fn context(s: &str, r: Range<usize>) -> String {
    const SIDE: usize = 40;
    let mut a = r.start.saturating_sub(SIDE);
    while !s.is_char_boundary(a) {
        a -= 1;
    }
    let mut b = (r.end + SIDE).min(s.len());
    while !s.is_char_boundary(b) {
        b += 1;
    }
    let mut out = String::new();
    if a > 0 {
        out.push('…');
    }
    out.push_str(&s[a..r.start]);
    out.push_str("**");
    out.push_str(&s[r.clone()]);
    out.push_str("**");
    out.push_str(&s[r.end..b]);
    if b < s.len() {
        out.push('…');
    }
    out.replace('\u{FFFC}', "").replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use wordcraft_doc::props::CharProps;

    #[test]
    fn options_change_what_matches() {
        let hay = "Cat, cat, concat and CAT.";
        assert_eq!(find_all(hay, &Query::new("cat")).len(), 4);
        assert_eq!(find_all(hay, &Query { needle: "cat", match_case: true, whole_word: false }).len(), 2);
        assert_eq!(find_all(hay, &Query { needle: "cat", match_case: false, whole_word: true }).len(), 3);
        assert_eq!(find_all(hay, &Query { needle: "cat", match_case: true, whole_word: true }).len(), 1);
        assert_eq!(find_all("ÄÖü straße", &Query::new("äöÜ")), vec![0..6]);
        assert_eq!(find_ci("x Grüße y", "GRÜSSE"), None);
        assert_eq!(find_ci("x Grüße y", "grüSSe"), None);
        assert_eq!(find_ci("x Grüße y", "GRÜßE"), Some(2..9));
        assert!(find_all("aaa", &Query::new("")).is_empty());
    }

    #[test]
    fn replacing_keeps_markers_and_formatting() {
        let bold = CharProps { bold: Some(true), ..Default::default() };
        let text = format!("The qui{}ck fox{}", Mark::Start(1).token(), Mark::End(1).token());
        let mut p = Paragraph::with_text(&text, bold.clone());
        let mut doc = Document::default();
        doc.body = vec![wordcraft_doc::para_block(p.clone())];
        assert_eq!(find_in_doc(&doc, &Query::new("quick"), 5).0, 1);
        assert_eq!(replace_in_para(&mut p, &Query::new("quick"), "slow", 9), 1);
        assert_eq!(extras::strip(&p.text), "The slow fox");
        assert_eq!(extras::marks(&p.text).len(), 2, "{:?}", p.text);
        assert_eq!(p.props_of_char(4).bold, Some(true));
        let n = replace_in_doc(&mut doc, &Query { needle: "FOX", match_case: false, whole_word: true }, "dog", None);
        assert_eq!(n, 1);
        let mut all = String::new();
        extras::each_para(&doc.body, &mut |p| all.push_str(&extras::strip(&p.text)));
        assert_eq!(all, "The quick dog");
    }
}
