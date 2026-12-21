//! Text edits the assistant applies with `editor_patch`, and the search behind
//! `editor_find`. Pure functions over `\n` text, so they are unit tested here.
//!
//! An edit is one of:
//! - `{ old, new, all? }`: replace an exact snippet (it must occur once unless
//!   `all` is true);
//! - `{ find, replace, regex?, case_sensitive?, all? }`: find and replace, the
//!   window's Replace / Replace all (regex replacements may use `$1`);
//! - `{ start_line, end_line?, text }`: replace whole lines (1-based,
//!   inclusive; `text` "" deletes them);
//! - `{ insert_at, text }`: insert lines before line `insert_at` (one past the
//!   last line appends).

use regex::{Regex, RegexBuilder};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    Exact { old: String, new: String, all: bool },
    Find { find: String, replace: String, regex: bool, case_sensitive: bool, all: bool },
    Lines { start: usize, end: usize, text: String },
    Insert { at: usize, text: String },
}

/// A changed region in the resulting text, 1-based inclusive lines. A pure
/// deletion is reported as the line where the text was removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone)]
pub struct Applied {
    pub content: String,
    pub changed: Vec<Range>,
    pub replacements: usize,
}

fn str_field(o: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| o.get(*k).and_then(|v| v.as_str()).map(str::to_string))
}

fn num_field(o: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<usize> {
    keys.iter().find_map(|k| {
        let v = o.get(*k)?;
        v.as_u64().map(|n| n as usize).or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    })
}

fn bool_field(o: &serde_json::Map<String, Value>, key: &str) -> Option<bool> {
    o.get(key).and_then(|v| v.as_bool())
}

/// Parse the `edits` parameter (an array, or a single edit object).
pub fn parse_edits(v: &Value) -> Result<Vec<Edit>, String> {
    let items: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![v],
        _ => return Err("`edits` must be an array of edit objects".into()),
    };
    if items.is_empty() {
        return Err("`edits` is empty".into());
    }
    items.into_iter().enumerate().map(|(i, item)| parse_one(item).map_err(|e| format!("edit {}: {e}", i + 1))).collect()
}

fn parse_one(v: &Value) -> Result<Edit, String> {
    let o = v.as_object().ok_or("each edit must be an object")?;
    let all = bool_field(o, "all").or_else(|| bool_field(o, "replace_all")).unwrap_or(false);
    if let Some(old) = str_field(o, &["old", "old_text", "search"]) {
        let new = str_field(o, &["new", "new_text", "replacement"]).unwrap_or_default();
        if old.is_empty() {
            return Err("`old` is empty".into());
        }
        return Ok(Edit::Exact { old, new, all });
    }
    if let Some(find) = str_field(o, &["find", "pattern"]) {
        if find.is_empty() {
            return Err("`find` is empty".into());
        }
        let replace = str_field(o, &["replace", "with"]).unwrap_or_default();
        return Ok(Edit::Find {
            find,
            replace,
            regex: bool_field(o, "regex").unwrap_or(false),
            case_sensitive: bool_field(o, "case_sensitive").unwrap_or(true),
            all,
        });
    }
    let text = str_field(o, &["text", "content", "lines"]).unwrap_or_default();
    if let Some(at) = num_field(o, &["insert_at", "insert_before", "insert_line"]) {
        return Ok(Edit::Insert { at, text });
    }
    if let Some(start) = num_field(o, &["start_line", "line", "from_line"]) {
        let end = num_field(o, &["end_line", "to_line"]).unwrap_or(start);
        return Ok(Edit::Lines { start, end, text });
    }
    Err("an edit needs `old`/`new`, `find`/`replace`, `start_line`/`text` or `insert_at`/`text`".into())
}

/// Build the regex for a find (literal unless `regex`).
pub fn build_regex(find: &str, regex: bool, case_sensitive: bool) -> Result<Regex, String> {
    let pattern = if regex { find.to_string() } else { regex::escape(find) };
    RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .multi_line(true)
        .size_limit(1 << 22)
        .build()
        .map_err(|e| format!("invalid regular expression: {e}"))
}

fn line_of(text: &str, byte: usize) -> usize {
    text.as_bytes()[..byte.min(text.len())].iter().filter(|&&b| b == b'\n').count() + 1
}

fn count_lines(s: &str) -> usize {
    s.bytes().filter(|&b| b == b'\n').count()
}

/// Byte offset where 1-based `line` starts (`line` may be one past the end).
fn line_start(text: &str, line: usize) -> Option<usize> {
    if line == 0 {
        return None;
    }
    if line == 1 {
        return Some(0);
    }
    let mut seen = 1;
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            seen += 1;
            if seen == line {
                return Some(i + 1);
            }
        }
    }
    None
}

fn total_lines(text: &str) -> usize {
    if text.is_empty() { 1 } else { count_lines(text) + if text.ends_with('\n') { 0 } else { 1 } }
}

/// Track changed ranges across sequential edits.
struct Tracker {
    ranges: Vec<Range>,
}

impl Tracker {
    /// Record a change that replaced lines `start..=old_end` with
    /// `start..=new_end` (in the text after the change).
    fn record(&mut self, start: usize, old_end: usize, new_end: usize) {
        let delta = new_end as isize - old_end as isize;
        for r in &mut self.ranges {
            if r.start > old_end {
                r.start = (r.start as isize + delta).max(1) as usize;
                r.end = (r.end as isize + delta).max(1) as usize;
            } else if r.end >= start {
                // Overlaps the edited block: widen it to cover the new block.
                r.start = r.start.min(start);
                r.end = (r.end as isize + delta).max(new_end as isize) as usize;
            }
        }
        self.ranges.push(Range { start, end: new_end.max(start) });
        self.ranges.sort_by_key(|r| r.start);
        let mut merged: Vec<Range> = Vec::new();
        for r in self.ranges.drain(..) {
            if let Some(last) = merged.last_mut() {
                if r.start <= last.end + 1 {
                    last.end = last.end.max(r.end);
                    continue;
                }
            }
            merged.push(r);
        }
        self.ranges = merged;
    }
}

/// Replace `[from, to)` bytes with `with`, recording the changed lines.
fn splice(text: &mut String, from: usize, to: usize, with: &str, tracker: &mut Tracker) {
    let start = line_of(text, from);
    let old_end = start + count_lines(&text[from..to]);
    text.replace_range(from..to, with);
    let new_end = start + count_lines(with);
    tracker.record(start, old_end, new_end);
}

/// Apply edits in order.
pub fn apply(content: &str, edits: &[Edit]) -> Result<Applied, String> {
    let mut text = content.to_string();
    let mut tracker = Tracker { ranges: Vec::new() };
    let mut replacements = 0usize;
    for (i, edit) in edits.iter().enumerate() {
        let n = i + 1;
        match edit {
            Edit::Exact { old, new, all } => {
                let hits: Vec<usize> = text.match_indices(old.as_str()).map(|(at, _)| at).collect();
                if hits.is_empty() {
                    return Err(format!(
                        "edit {n}: `old` was not found. Read the file again and copy the text exactly (indentation and line breaks included)"
                    ));
                }
                if hits.len() > 1 && !all {
                    return Err(format!(
                        "edit {n}: `old` occurs {} times. Add surrounding lines to make it unique, or set `all: true`",
                        hits.len()
                    ));
                }
                for at in hits.into_iter().rev() {
                    splice(&mut text, at, at + old.len(), new, &mut tracker);
                    replacements += 1;
                }
            }
            Edit::Find { find, replace, regex, case_sensitive, all } => {
                let re = build_regex(find, *regex, *case_sensitive).map_err(|e| format!("edit {n}: {e}"))?;
                let found: Vec<(usize, usize, String)> = re
                    .captures_iter(&text)
                    .filter(|c| c.get(0).is_some_and(|m| !m.as_str().is_empty()))
                    .take(if *all { usize::MAX } else { 1 })
                    .map(|c| {
                        let m = c.get(0).expect("match");
                        let mut out = String::new();
                        if *regex {
                            c.expand(replace, &mut out);
                        } else {
                            out.push_str(replace);
                        }
                        (m.start(), m.end(), out)
                    })
                    .collect();
                if found.is_empty() {
                    return Err(format!("edit {n}: `{find}` was not found"));
                }
                for (from, to, with) in found.into_iter().rev() {
                    splice(&mut text, from, to, &with, &mut tracker);
                    replacements += 1;
                }
            }
            Edit::Lines { start, end, text: with } => {
                let total = total_lines(&text);
                if *start == 0 || *start > total || end < start {
                    return Err(format!("edit {n}: lines {start}-{end} are outside the file (it has {total} lines)"));
                }
                let end = (*end).min(total);
                let from = line_start(&text, *start).unwrap_or(text.len());
                let to = line_start(&text, end + 1).unwrap_or(text.len());
                let mut with = with.clone();
                // Whole lines in, whole lines out: keep the line break that
                // ended the replaced block.
                let block_had_newline = text[from..to].ends_with('\n');
                if block_had_newline && !with.is_empty() && !with.ends_with('\n') {
                    with.push('\n');
                }
                if with.is_empty() && !block_had_newline && from > 0 {
                    // Deleting the last line(s): also drop the break before them.
                    splice(&mut text, from - 1, to, "", &mut tracker);
                } else {
                    splice(&mut text, from, to, &with, &mut tracker);
                }
                replacements += 1;
            }
            Edit::Insert { at, text: with } => {
                let total = total_lines(&text);
                if *at == 0 || *at > total + 1 {
                    return Err(format!("edit {n}: insert_at {at} is outside the file (1 to {})", total + 1));
                }
                let mut with = with.clone();
                let pos = match line_start(&text, *at) {
                    Some(p) if *at <= total => p,
                    _ => {
                        // Append after the last line.
                        if !text.is_empty() && !text.ends_with('\n') {
                            with.insert(0, '\n');
                        }
                        text.len()
                    }
                };
                if pos < text.len() && !with.ends_with('\n') {
                    with.push('\n');
                }
                splice(&mut text, pos, pos, &with, &mut tracker);
                replacements += 1;
            }
        }
    }
    Ok(Applied { content: text, changed: tracker.ranges, replacements })
}

/// The block of lines that differs between `old` and `new` (in `new`'s
/// numbering), from their common leading and trailing lines. Empty when equal.
pub fn changed_span(old: &str, new: &str) -> Vec<Range> {
    if old == new {
        return Vec::new();
    }
    let a: Vec<&str> = old.split('\n').collect();
    let b: Vec<&str> = new.split('\n').collect();
    let mut p = 0;
    while p < a.len() && p < b.len() && a[p] == b[p] {
        p += 1;
    }
    let mut s = 0;
    while s < a.len() - p && s < b.len() - p && a[a.len() - 1 - s] == b[b.len() - 1 - s] {
        s += 1;
    }
    let start = p + 1;
    let end = (b.len() - s).max(start);
    vec![Range { start, end }]
}

/// One search hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub line: usize,
    /// 1-based column in characters.
    pub column: usize,
    pub text: String,
    pub line_text: String,
}

/// Search `content`, returning at most `max` hits and the total count.
pub fn find(content: &str, re: &Regex, max: usize) -> (Vec<Hit>, usize) {
    let mut hits = Vec::new();
    let mut total = 0usize;
    let mut line = 1usize;
    let mut line_begin = 0usize;
    let mut scanned = 0usize;
    for m in re.find_iter(content) {
        if m.as_str().is_empty() {
            continue;
        }
        total += 1;
        if hits.len() >= max {
            continue;
        }
        for (i, b) in content.as_bytes()[scanned..m.start()].iter().enumerate() {
            if *b == b'\n' {
                line += 1;
                line_begin = scanned + i + 1;
            }
        }
        scanned = m.start();
        let line_end = content[line_begin..].find('\n').map(|e| line_begin + e).unwrap_or(content.len());
        let mut line_text: String = content[line_begin..line_end].chars().take(300).collect();
        if line_end - line_begin > line_text.len() {
            line_text.push_str(" ...");
        }
        hits.push(Hit {
            line,
            column: content[line_begin..m.start()].chars().count() + 1,
            text: m.as_str().chars().take(200).collect(),
            line_text,
        });
    }
    (hits, total)
}

/// Slice 1-based inclusive lines out of `content`, returning the lines and the
/// total number of lines.
pub fn slice_lines(content: &str, start: usize, end: usize) -> (Vec<&str>, usize) {
    let mut lines: Vec<&str> = content.split('\n').collect();
    if content.ends_with('\n') {
        lines.pop();
    }
    let total = lines.len().max(1);
    if lines.is_empty() {
        return (vec![""], 1);
    }
    let s = start.max(1).min(lines.len());
    let e = end.max(s).min(lines.len());
    (lines[s - 1..e].to_vec(), total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(content: &str, edits: Value) -> Result<Applied, String> {
        apply(content, &parse_edits(&edits)?)
    }

    #[test]
    fn exact_replace_once() {
        let a = run("fn a() {}\nfn b() {}\n", json!([{ "old": "fn b", "new": "fn c" }])).unwrap();
        assert_eq!(a.content, "fn a() {}\nfn c() {}\n");
        assert_eq!(a.changed, vec![Range { start: 2, end: 2 }]);
    }

    #[test]
    fn exact_replace_ambiguous_and_missing() {
        assert!(run("x x", json!([{ "old": "x", "new": "y" }])).unwrap_err().contains("2 times"));
        assert!(run("x", json!([{ "old": "z", "new": "y" }])).unwrap_err().contains("not found"));
        let a = run("x x", json!([{ "old": "x", "new": "y", "all": true }])).unwrap();
        assert_eq!(a.content, "y y");
        assert_eq!(a.replacements, 2);
    }

    #[test]
    fn regex_find_replace() {
        let a = run("let a = 1;\nlet b = 2;\n", json!([{ "find": "let (\\w)", "replace": "const $1", "regex": true, "all": true }])).unwrap();
        assert_eq!(a.content, "const a = 1;\nconst b = 2;\n");
        assert_eq!(a.changed, vec![Range { start: 1, end: 2 }]);
        let a = run("Foo foo", json!([{ "find": "FOO", "replace": "bar", "case_sensitive": false }])).unwrap();
        assert_eq!(a.content, "bar foo");
    }

    #[test]
    fn line_edits() {
        let a = run("1\n2\n3\n4\n", json!([{ "start_line": 2, "end_line": 3, "text": "two\nthree\nthree-b" }])).unwrap();
        assert_eq!(a.content, "1\ntwo\nthree\nthree-b\n4\n");
        assert_eq!(a.changed, vec![Range { start: 2, end: 5 }]);

        let a = run("1\n2\n3\n", json!([{ "start_line": 2, "text": "" }])).unwrap();
        assert_eq!(a.content, "1\n3\n");

        let a = run("1\n2", json!([{ "start_line": 2, "text": "" }])).unwrap();
        assert_eq!(a.content, "1");

        assert!(run("1\n", json!([{ "start_line": 5, "text": "x" }])).is_err());
    }

    #[test]
    fn insert_lines() {
        let a = run("a\nc\n", json!([{ "insert_at": 2, "text": "b" }])).unwrap();
        assert_eq!(a.content, "a\nb\nc\n");
        let a = run("a\nb", json!([{ "insert_at": 3, "text": "c" }])).unwrap();
        assert_eq!(a.content, "a\nb\nc");
        let a = run("", json!([{ "insert_at": 1, "text": "x\n" }])).unwrap();
        assert_eq!(a.content, "x\n");
    }

    #[test]
    fn ranges_shift_across_edits() {
        // First edit at line 5, second inserts two lines at the top: the first
        // range moves down by two.
        let a = run(
            "1\n2\n3\n4\n5\n",
            json!([{ "old": "5", "new": "five" }, { "insert_at": 1, "text": "a\nb" }]),
        )
        .unwrap();
        assert_eq!(a.content, "a\nb\n1\n2\n3\n4\nfive\n");
        assert_eq!(a.changed, vec![Range { start: 1, end: 3 }, Range { start: 7, end: 7 }]);
    }

    #[test]
    fn find_hits_with_lines_and_columns() {
        let re = build_regex("o", false, true).unwrap();
        let (hits, total) = find("foo\nbar\nbo", &re, 2);
        assert_eq!(total, 3);
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[0].line, hits[0].column), (1, 2));
        assert_eq!((hits[1].line, hits[1].column), (1, 3));
        let (hits, _) = find("foo\nbar\nbo", &re, 10);
        assert_eq!((hits[2].line, hits[2].column, hits[2].line_text.as_str()), (3, 2, "bo"));
    }

    #[test]
    fn span_of_a_rewrite() {
        assert_eq!(changed_span("a\nb\nc\n", "a\nB\nc\n"), vec![Range { start: 2, end: 2 }]);
        assert_eq!(changed_span("a\nc", "a\nb\nb2\nc"), vec![Range { start: 2, end: 3 }]);
        assert!(changed_span("x", "x").is_empty());
    }

    #[test]
    fn slices() {
        let (l, total) = slice_lines("a\nb\nc\n", 2, 9);
        assert_eq!(l, vec!["b", "c"]);
        assert_eq!(total, 3);
    }

    #[test]
    fn parse_errors() {
        assert!(parse_edits(&json!([])).is_err());
        assert!(parse_edits(&json!([{ "foo": 1 }])).is_err());
        assert!(parse_edits(&json!("x")).is_err());
    }
}
