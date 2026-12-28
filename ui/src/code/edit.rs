//! Editing helpers of a code editor, without a display (LiteAura's Editor
//! `core.js`): the indent unit a text uses, indent and outdent of whole lines,
//! comment toggling and the indentation of a new line.

/// How a language writes comments, for the comment toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comment {
    /// A line comment (`//`, `#`, `--`).
    Line(&'static str),
    /// A block comment pair (`/*`, `*/`; `<!--`, `-->`).
    Block(&'static str, &'static str),
}

/// What a new line typed after an opener gets, beyond the brackets
/// (LiteAura's `autoIndent`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndentRules {
    /// A line ending with `:` opens a block (Python, YAML).
    pub colon: bool,
    /// A line ending with an open tag opens a block (HTML, XML).
    pub tags: bool,
}

/// The indent unit a text uses: a tab, or 2 or 4 spaces (`fallback` when the
/// text says nothing). Reads at most 2000 lines.
pub fn detect_indent<'a>(lines: impl Iterator<Item = &'a str>, fallback: &'static str) -> &'static str {
    let (mut tabs, mut prev) = (0usize, 0usize);
    let mut widths = [0usize; 3]; // 2, 4, 8
    for line in lines.take(2000) {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let w = line.len() - line.trim_start_matches(' ').len();
        match w.abs_diff(prev) {
            2 => widths[0] += 1,
            4 => widths[1] += 1,
            8 => widths[2] += 1,
            _ => {}
        }
        prev = w;
    }
    let spaced: usize = widths.iter().sum();
    if tabs > spaced && tabs > 0 {
        return "\t";
    }
    if spaced == 0 {
        return fallback;
    }
    // The most frequent step; ties go to the smaller one, as a stable sort does.
    let best = (0..3).max_by(|&a, &b| widths[a].cmp(&widths[b]).then(b.cmp(&a))).unwrap_or(1);
    if best == 0 {
        "  "
    } else {
        "    "
    }
}

/// Indents every line of `block` by `unit` (empty lines stay empty).
pub fn indent_block(block: &str, unit: &str) -> String {
    block.split('\n').map(|l| if l.is_empty() { l.to_string() } else { format!("{unit}{l}") }).collect::<Vec<_>>().join("\n")
}

/// Removes one indent unit (a tab, or up to its width in spaces) from each line.
pub fn outdent_block(block: &str, unit: &str) -> String {
    let width = if unit == "\t" { 4 } else { unit.len() };
    block
        .split('\n')
        .map(|l| {
            if let Some(rest) = l.strip_prefix('\t') {
                return rest;
            }
            let spaces = l.len() - l.trim_start_matches(' ').len();
            &l[spaces.min(width)..]
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// How far a line is indented: bytes of blanks that take one byte each, so that every line
/// of a block can be cut there.
fn lead(l: &str) -> usize {
    l.len() - l.trim_start_matches([' ', '\t']).len()
}

/// Comments or uncomments a block of whole lines.
pub fn toggle_comment_block(block: &str, syntax: Comment) -> String {
    match syntax {
        Comment::Line(tok) => {
            let lines: Vec<&str> = block.split('\n').collect();
            let filled: Vec<&&str> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
            if filled.is_empty() {
                return block.to_string();
            }
            if filled.iter().all(|l| l.trim_start().starts_with(tok)) {
                return lines
                    .iter()
                    .map(|l| match l.find(tok) {
                        Some(at) if l[..at].trim().is_empty() => {
                            let after = &l[at + tok.len()..];
                            format!("{}{}", &l[..at], after.strip_prefix(' ').unwrap_or(after))
                        }
                        _ => l.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            let indent = filled.iter().map(|l| lead(l)).min().unwrap_or(0);
            lines
                .iter()
                .map(|l| if l.trim().is_empty() { l.to_string() } else { format!("{}{tok} {}", &l[..indent], &l[indent..]) })
                .collect::<Vec<_>>()
                .join("\n")
        }
        Comment::Block(open, close) => {
            let trimmed = block.trim();
            if trimmed.starts_with(open) && trimmed.ends_with(close) && trimmed.len() >= open.len() + close.len() {
                let at = block.find(open).unwrap_or(0);
                let tail = block.rfind(close).unwrap_or(block.len());
                let mut inner = &block[at + open.len()..tail];
                inner = inner.strip_prefix(' ').unwrap_or(inner);
                inner = inner.strip_suffix(' ').unwrap_or(inner);
                return format!("{}{inner}{}", &block[..at], &block[tail + close.len()..]);
            }
            let n = lead(block);
            format!("{}{open} {} {close}", &block[..n], &block[n..])
        }
    }
}

/// The matching closer of an opening bracket.
pub fn closer_of(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

/// The matching opener of a closing bracket.
pub fn opener_of(c: char) -> Option<char> {
    match c {
        ')' => Some('('),
        ']' => Some('['),
        '}' => Some('{'),
        _ => None,
    }
}

/// The indentation of a new line typed between `before` and `after` (the text
/// left and right of the caret on its line), and, when the caret sits between
/// a bracket pair, the indentation of the line the closer moves to.
pub fn auto_indent(before: &str, after: &str, unit: &str, rules: IndentRules) -> (String, Option<String>) {
    let base = &before[..before.len() - before.trim_start_matches([' ', '\t']).len()];
    let trimmed = before.trim_end();
    let last = trimmed.chars().next_back();
    let mut extra = "";
    if last.and_then(closer_of).is_some() || (last == Some(':') && rules.colon) || (rules.tags && opens_tag(trimmed)) {
        extra = unit;
    }
    let between = !extra.is_empty() && last.and_then(closer_of).is_some_and(|c| after.trim_start().starts_with(c));
    (format!("{base}{extra}"), between.then(|| base.to_string()))
}

/// Whether `s` ends with an open tag (`<div class="a">`), not a closing or
/// self-closing one.
fn opens_tag(s: &str) -> bool {
    if !s.ends_with('>') || s.ends_with("/>") {
        return false;
    }
    let Some(lt) = s.rfind('<') else { return false };
    let tag = &s[lt + 1..];
    tag.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && !s[lt..].contains("</")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_detection() {
        assert_eq!(detect_indent("a\n\tb\n\tc".split('\n'), "    "), "\t");
        assert_eq!(detect_indent("a\n  b\n    c\n  d".split('\n'), "    "), "  ");
        assert_eq!(detect_indent("a\n    b\n        c".split('\n'), "  "), "    ");
        assert_eq!(detect_indent("a\nb".split('\n'), "  "), "  ");
    }

    #[test]
    fn indent_and_outdent() {
        assert_eq!(indent_block("a\n\nb", "  "), "  a\n\n  b");
        assert_eq!(outdent_block("    a\n  b\n\tc\nd", "    "), "a\nb\nc\nd");
        assert_eq!(outdent_block("      a", "  "), "    a");
    }

    #[test]
    fn comments() {
        let c = Comment::Line("//");
        assert_eq!(toggle_comment_block("  a\n    b", c), "  // a\n  //   b");
        assert_eq!(toggle_comment_block("  // a\n  //   b", c), "  a\n    b");
        assert_eq!(toggle_comment_block("\n", c), "\n");
        let b = Comment::Block("<!--", "-->");
        assert_eq!(toggle_comment_block("  <p>x</p>", b), "  <!-- <p>x</p> -->");
        assert_eq!(toggle_comment_block("  <!-- <p>x</p> -->", b), "  <p>x</p>");
    }

    #[test]
    fn new_line_indent() {
        let r = IndentRules::default();
        assert_eq!(auto_indent("    foo {", "}", "    ", r), ("        ".into(), Some("    ".into())));
        assert_eq!(auto_indent("  x = 1", "", "  ", r), ("  ".into(), None));
        assert_eq!(auto_indent("def f():", "", "    ", IndentRules { colon: true, tags: false }).0, "    ");
        assert_eq!(auto_indent("def f():", "", "    ", r).0, "");
        let html = IndentRules { colon: false, tags: true };
        assert_eq!(auto_indent("<div class=\"a\">", "", "  ", html).0, "  ");
        assert_eq!(auto_indent("<br/>", "", "  ", html).0, "");
        assert_eq!(auto_indent("<p>x</p>", "", "  ", html).0, "");
    }

    #[test]
    fn wide_spaces_are_text() {
        // They are more than a byte: cut by count, they broke in the middle.
        let c = Comment::Line("//");
        let s = "    a\n\u{3000}\u{a0}b";
        assert_eq!(toggle_comment_block(&toggle_comment_block(s, c), c), s);
    }
}
