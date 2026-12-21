//! Find and replace over a tab's text (LiteAura's `buildSearch`, `findAll`,
//! `replacementFor`): literal or regular expression, match case, whole word,
//! at most [`MATCH_CAP`] matches. The text is searched chunk by chunk (each
//! chunk ends at a line end), so a 5 MB file is never copied to search it; a
//! match cannot cross a chunk, which only matters to a pattern spanning lines.

use lite_ui::code::Buffer;
use regex::{Regex, RegexBuilder};

/// Most matches counted and marked.
pub const MATCH_CAP: usize = 20_000;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Opts {
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

/// The pattern for `query`; None for an empty query or a bad expression.
pub fn build(query: &str, o: Opts) -> Option<Regex> {
    if query.is_empty() {
        return None;
    }
    let mut src = if o.regex { query.to_string() } else { regex::escape(query) };
    if o.word {
        src = format!(r"\b(?:{src})\b");
    }
    RegexBuilder::new(&src).case_insensitive(!o.case).multi_line(true).size_limit(1 << 22).build().ok()
}

/// Every match as byte ranges, empty ones skipped, at most `cap`.
pub fn find_all(buf: &Buffer, re: &Regex, cap: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (base, s) in buf.chunks() {
        for m in re.find_iter(s) {
            if m.start() == m.end() {
                continue;
            }
            out.push((base + m.start(), base + m.end()));
            if out.len() >= cap {
                return out;
            }
        }
    }
    out
}

/// The replacement for one matched text (`$1` groups expanded for a regex).
pub fn replacement_for(matched: &str, re: &Regex, with: &str, regex: bool) -> String {
    if !regex {
        return with.to_string();
    }
    match re.captures(matched) {
        Some(c) => {
            let mut out = String::new();
            c.expand(with, &mut out);
            out
        }
        None => with.to_string(),
    }
}

/// Replaces every match in `text`; the new text and the count.
pub fn replace_all(text: &str, re: &Regex, with: &str, regex: bool) -> (String, usize) {
    let mut n = 0;
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for c in re.captures_iter(text) {
        let m = c.get(0).expect("whole match");
        if m.start() == m.end() {
            continue;
        }
        out.push_str(&text[last..m.start()]);
        if regex {
            c.expand(with, &mut out);
        } else {
            out.push_str(with);
        }
        last = m.end();
        n += 1;
    }
    out.push_str(&text[last..]);
    (out, n)
}

/// The match to show first: the first one at or after `caret`.
pub fn first_from(ranges: &[(usize, usize)], caret: usize) -> Option<usize> {
    if ranges.is_empty() {
        return None;
    }
    Some(ranges.iter().position(|&(a, _)| a >= caret).unwrap_or(0))
}

/// The next (`dir` > 0) or previous match from the selection `sel`
/// (LiteAura's `step`).
pub fn step(ranges: &[(usize, usize)], sel: (usize, usize), dir: i32) -> Option<usize> {
    if ranges.is_empty() {
        return None;
    }
    let (s, e) = sel;
    if dir > 0 {
        let mut i = ranges.iter().position(|&(a, _)| a >= e).unwrap_or(0);
        if ranges[i] == (s, e) {
            i = (i + 1) % ranges.len();
        }
        Some(i)
    } else {
        Some(ranges.iter().rposition(|&(_, b)| b <= s).unwrap_or(ranges.len() - 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cargo test --release -p lite-editor bench_5mb -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_5mb() {
        let line = "0012345 lorem ipsum dolor sit amet consectetur adipiscing elit sed do\n";
        let text = line.repeat(5 * 1024 * 1024 / line.len());
        let t0 = std::time::Instant::now();
        let buf = Buffer::new(&text);
        let load = t0.elapsed();
        for (q, o) in [("dolor", Opts::default()), ("Lorem", Opts { case: true, ..Opts::default() }), ("d[a-z]+r", Opts { regex: true, ..Opts::default() })] {
            let re = build(q, o).unwrap();
            let t = std::time::Instant::now();
            let n = find_all(&buf, &re, MATCH_CAP).len();
            eprintln!("find {q:?}: {n} matches in {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
        }
        eprintln!("buffer of {} lines in {:.1} ms", buf.line_count(), load.as_secs_f64() * 1000.0);
    }

    #[test]
    fn finds_and_replaces() {
        let buf = Buffer::new("Foo foo food\nfoo\n");
        let re = build("foo", Opts::default()).unwrap();
        assert_eq!(find_all(&buf, &re, 100), vec![(0, 3), (4, 7), (8, 11), (13, 16)]);
        let re = build("foo", Opts { case: true, word: true, regex: false }).unwrap();
        assert_eq!(find_all(&buf, &re, 100), vec![(4, 7), (13, 16)]);
        assert_eq!(find_all(&buf, &build("o", Opts::default()).unwrap(), 3).len(), 3);
        assert!(build("(", Opts { regex: true, ..Opts::default() }).is_none());
        assert!(build("(", Opts::default()).is_some());
        let re = build(r"(\w+)@(\w+)", Opts { regex: true, ..Opts::default() }).unwrap();
        assert_eq!(replacement_for("a@b", &re, "$2 at $1", true), "b at a");
        assert_eq!(replace_all("a@b c@d", &re, "${2}_$1", true), ("b_a d_c".to_string(), 2));
        let re = build("a.b", Opts::default()).unwrap();
        assert_eq!(replace_all("a.b axb", &re, "$1", false), ("$1 axb".to_string(), 1));
        let big = "word\n".repeat(5000);
        let buf = Buffer::new(&big);
        let re = build("word", Opts::default()).unwrap();
        let all = find_all(&buf, &re, MATCH_CAP);
        assert_eq!(all.len(), 5000);
        assert!(all.windows(2).all(|w| w[0].1 <= w[1].0));
        assert_eq!(&big[all[4999].0..all[4999].1], "word");
    }

    #[test]
    fn steps() {
        let r = [(0, 2), (5, 7), (9, 11)];
        assert_eq!(first_from(&r, 3), Some(1));
        assert_eq!(first_from(&r, 10), Some(0));
        assert_eq!(step(&r, (5, 7), 1), Some(2));
        assert_eq!(step(&r, (3, 3), 1), Some(1));
        assert_eq!(step(&r, (9, 11), 1), Some(0));
        assert_eq!(step(&r, (5, 7), -1), Some(0));
        assert_eq!(step(&r, (0, 2), -1), Some(2));
        assert_eq!(step(&[], (0, 0), 1), None);
    }
}
