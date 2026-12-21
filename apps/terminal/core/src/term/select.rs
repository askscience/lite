//! Selection, copying, find in the scrollback and links under the pointer.
//! Everything works on absolute lines ([`Term::abs_line`]), so it stays on
//! its text while output scrolls.

use super::cell::Cell;
use super::Term;

/// A cell position: an absolute line and a column.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Point {
    pub line: u64,
    pub col: usize,
}

impl Point {
    pub fn new(line: u64, col: usize) -> Point {
        Point { line, col }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Unit {
    /// Cell by cell (a drag).
    #[default]
    Cell,
    /// Whole words (a double click).
    Word,
    /// Whole lines (a triple click).
    Line,
}

/// A selection from where it started to where the pointer is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Selection {
    pub anchor: Point,
    pub head: Point,
    pub unit: Unit,
    /// The terminal's [`Term::generation`] when it was made.
    pub generation: u64,
}

/// Characters that end a word for a double click (besides spaces).
const WORD_STOPS: &str = "\"'`()[]{}<>|│;,";

fn is_word(c: char) -> bool {
    !c.is_whitespace() && !WORD_STOPS.contains(c)
}

impl Selection {
    pub fn new(at: Point, unit: Unit, term: &Term) -> Selection {
        Selection { anchor: at, head: at, unit, generation: term.generation }
    }

    /// The selected cells, from the first to the last (both included), with
    /// words and lines widened.
    pub fn range(&self, term: &Term) -> (Point, Point) {
        let (mut a, mut b) = if self.anchor <= self.head { (self.anchor, self.head) } else { (self.head, self.anchor) };
        match self.unit {
            Unit::Cell => {}
            Unit::Word => {
                a = word_edge(term, a, false);
                b = word_edge(term, b, true);
            }
            Unit::Line => {
                // Whole logical lines: wrapped rows go with them.
                while a.line > term.first_line() && line_wraps(term, a.line - 1) {
                    a.line -= 1;
                }
                while line_wraps(term, b.line) && b.line + 1 < term.end_line() {
                    b.line += 1;
                }
                a.col = 0;
                b.col = term.cols() - 1;
            }
        }
        (a, b)
    }

    /// Whether the selection still means what it meant (no reflow since).
    pub fn valid(&self, term: &Term) -> bool {
        self.generation == term.generation && self.anchor.line >= term.first_line()
    }

    /// Whether a cell is selected, for a range from [`Selection::range`].
    pub fn contains((a, b): (Point, Point), line: u64, col: usize) -> bool {
        if line < a.line || line > b.line {
            return false;
        }
        (line > a.line || col >= a.col) && (line < b.line || col <= b.col)
    }

    /// The selected text: rows joined where they wrapped, trailing blanks cut.
    pub fn text(&self, term: &Term) -> String {
        let (a, b) = self.range(term);
        range_text(term, a, b)
    }
}

fn line_wraps(term: &Term, line: u64) -> bool {
    let mut s = Vec::new();
    term.line_cells(line, &mut s).is_some_and(|(_, w)| w)
}

/// The text between two points (both included).
pub fn range_text(term: &Term, a: Point, b: Point) -> String {
    let mut out = String::new();
    let mut scratch = Vec::new();
    for line in a.line..=b.line {
        let Some((cells, wrapped)) = term.line_cells(line, &mut scratch) else { break };
        let from = if line == a.line { a.col } else { 0 };
        let to = if line == b.line { (b.col + 1).min(cells.len()) } else { cells.len() };
        let mut s = String::new();
        for c in cells.get(from..to).unwrap_or(&[]) {
            if !c.is_spacer() {
                s.push(c.ch);
            }
        }
        if !(wrapped && line != b.line) {
            let t = s.trim_end().len();
            s.truncate(t);
        }
        out.push_str(&s);
        if line != b.line && !wrapped {
            out.push('\n');
        }
    }
    out
}

/// The first (`end` false) or last cell of the word at `p`, following wraps.
fn word_edge(term: &Term, p: Point, end: bool) -> Point {
    let mut scratch = Vec::new();
    let cells: Vec<Cell> = match term.line_cells(p.line, &mut scratch) {
        Some((c, _)) => c.to_vec(),
        None => return p,
    };
    let at = |c: usize| cells.get(c).map(|x| x.ch).unwrap_or(' ');
    let mut col = p.col.min(cells.len().saturating_sub(1));
    if cells.get(col).is_some_and(|c| c.is_spacer()) && col > 0 {
        col -= 1;
    }
    let target = is_word(at(col));
    if !target && at(col) != ' ' {
        // A single stop character selects itself.
        return Point::new(p.line, col);
    }
    let same = |c: usize| {
        let ch = at(c);
        if target {
            is_word(ch) || cells[c].is_spacer()
        } else {
            ch == ' '
        }
    };
    if end {
        while col + 1 < cells.len() && same(col + 1) {
            col += 1;
        }
        if col + 1 == cells.len() && target && line_wraps(term, p.line) && p.line + 1 < term.end_line() {
            let next = Point::new(p.line + 1, 0);
            let mut s2 = Vec::new();
            if term.line_cells(next.line, &mut s2).is_some_and(|(c, _)| c.first().is_some_and(|x| is_word(x.ch))) {
                return word_edge(term, next, true);
            }
        }
    } else {
        while col > 0 && same(col - 1) {
            col -= 1;
        }
        if col == 0 && target && p.line > term.first_line() && line_wraps(term, p.line - 1) {
            let mut s2 = Vec::new();
            if let Some((c, _)) = term.line_cells(p.line - 1, &mut s2) {
                let last = c.len() - 1;
                if is_word(c[last].ch) {
                    return word_edge(term, Point::new(p.line - 1, last), false);
                }
            }
        }
    }
    Point::new(p.line, col)
}

// ---------- logical lines ----------

/// A logical line: rows joined where they wrapped, as characters with the
/// cell each one sits in.
struct Logical {
    chars: Vec<char>,
    at: Vec<Point>,
}

/// Every logical line from `first` on, one call per line.
fn for_each_logical(term: &Term, mut f: impl FnMut(&Logical) -> bool) {
    let mut scratch = Vec::new();
    let mut lg = Logical { chars: Vec::new(), at: Vec::new() };
    let mut line = term.first_line();
    let end = term.end_line();
    while line < end {
        let Some((cells, wrapped)) = term.line_cells(line, &mut scratch) else { break };
        let used = if wrapped { cells.len() } else { cells.iter().rposition(|c| !c.is_empty()).map_or(0, |p| p + 1) };
        for (col, c) in cells[..used].iter().enumerate() {
            if !c.is_spacer() {
                lg.chars.push(c.ch);
                lg.at.push(Point::new(line, col));
            }
        }
        line += 1;
        if !wrapped || line >= end {
            if !f(&lg) {
                return;
            }
            lg.chars.clear();
            lg.at.clear();
        }
    }
}

/// A match of a search: its first and last cells.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Match {
    pub start: Point,
    pub end: Point,
}

/// How to search.
#[derive(Clone, Debug, Default)]
pub struct Query {
    pub text: String,
    pub case_sensitive: bool,
    pub regex: bool,
}

/// Every match in the history and the screen, in order, at most `limit`.
/// A regular expression that does not compile finds nothing (`Err`).
pub fn find_all(term: &Term, q: &Query, limit: usize) -> Result<Vec<Match>, String> {
    let mut out = Vec::new();
    if q.text.is_empty() {
        return Ok(out);
    }
    if q.regex {
        let pattern = if q.case_sensitive { q.text.clone() } else { format!("(?i){}", q.text) };
        let re = regex_lite::Regex::new(&pattern).map_err(|e| e.to_string())?;
        let mut s = String::new();
        let mut starts: Vec<usize> = Vec::new();
        for_each_logical(term, |lg| {
            s.clear();
            starts.clear();
            for c in &lg.chars {
                starts.push(s.len());
                s.push(*c);
            }
            for m in re.find_iter(&s) {
                if m.start() == m.end() {
                    continue;
                }
                let a = starts.partition_point(|&b| b < m.start());
                let b = starts.partition_point(|&b| b < m.end()) - 1;
                out.push(Match { start: lg.at[a], end: lg.at[b] });
                if out.len() >= limit {
                    return false;
                }
            }
            true
        });
        return Ok(out);
    }
    let fold = |c: char| if q.case_sensitive { c } else { c.to_lowercase().next().unwrap_or(c) };
    let needle: Vec<char> = q.text.chars().map(fold).collect();
    let mut hay: Vec<char> = Vec::new();
    for_each_logical(term, |lg| {
        hay.clear();
        hay.extend(lg.chars.iter().map(|&c| fold(c)));
        let n = needle.len();
        let mut i = 0;
        while i + n <= hay.len() {
            if hay[i] == needle[0] && hay[i..i + n] == needle[..] {
                out.push(Match { start: lg.at[i], end: lg.at[i + n - 1] });
                if out.len() >= limit {
                    return false;
                }
                i += n;
            } else {
                i += 1;
            }
        }
        true
    });
    Ok(out)
}

// ---------- links ----------

const SCHEMES: [&str; 5] = ["https://", "http://", "file://", "ftp://", "mailto:"];

/// A link under a cell: an OSC 8 hyperlink, or a URL written in the text.
/// Returns it with its first and last cells.
pub fn link_at(term: &Term, p: Point) -> Option<(String, Point, Point)> {
    let mut scratch = Vec::new();
    let (cells, _) = term.line_cells(p.line, &mut scratch)?;
    let id = cells.get(p.col)?.style.link;
    if id != 0 {
        let uri = term.link(id)?.to_string();
        let mut a = p.col;
        while a > 0 && cells[a - 1].style.link == id {
            a -= 1;
        }
        let mut b = p.col;
        while b + 1 < cells.len() && cells[b + 1].style.link == id {
            b += 1;
        }
        return Some((uri, Point::new(p.line, a), Point::new(p.line, b)));
    }
    // A URL in the text: find the logical line holding p.
    let mut first = p.line;
    while first > term.first_line() && line_wraps(term, first - 1) {
        first -= 1;
    }
    let mut chars = Vec::new();
    let mut at = Vec::new();
    let mut line = first;
    loop {
        let mut s = Vec::new();
        let Some((cells, wrapped)) = term.line_cells(line, &mut s) else { break };
        for (col, c) in cells.iter().enumerate() {
            if !c.is_spacer() {
                chars.push(c.ch);
                at.push(Point::new(line, col));
            }
        }
        if !wrapped || line + 1 >= term.end_line() || line > p.line + 8 {
            break;
        }
        line += 1;
    }
    let idx = at.iter().position(|q| *q == p || (q.line == p.line && q.col + 1 == p.col && cells_spacer(term, p)))?;
    let (a, b) = url_around(&chars, idx)?;
    Some((chars[a..=b].iter().collect(), at[a], at[b]))
}

fn cells_spacer(term: &Term, p: Point) -> bool {
    let mut s = Vec::new();
    term.line_cells(p.line, &mut s).and_then(|(c, _)| c.get(p.col).map(|c| c.is_spacer())).unwrap_or(false)
}

fn url_char(c: char) -> bool {
    !c.is_whitespace() && !matches!(c, '<' | '>' | '"' | '`' | '{' | '}' | '|' | '\\' | '^') && !c.is_control() && c != '│'
}

/// The URL covering index `i` of `chars`: its first and last index.
pub fn url_around(chars: &[char], i: usize) -> Option<(usize, usize)> {
    if !url_char(*chars.get(i)?) {
        return None;
    }
    let mut a = i;
    while a > 0 && url_char(chars[a - 1]) {
        a -= 1;
    }
    let mut b = i;
    while b + 1 < chars.len() && url_char(chars[b + 1]) {
        b += 1;
    }
    let word: String = chars[a..=b].iter().collect();
    // The scheme may start inside the word ("(see https://…").
    let (off, _) = SCHEMES.iter().filter_map(|s| word.find(s).map(|o| (o, s))).min_by_key(|(o, _)| *o)?;
    let start = a + word[..off].chars().count();
    if start > i {
        return None;
    }
    // Trailing punctuation is the sentence's, a closing bracket only when unmatched.
    let mut end = b;
    loop {
        let c = chars[end];
        let open = |o: char| chars[start..end].iter().filter(|&&x| x == o).count();
        let close = |x: char| chars[start..=end].iter().filter(|&&y| y == x).count();
        let drop = match c {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' => true,
            ')' => close(')') > open('('),
            ']' => close(']') > open('['),
            _ => false,
        };
        if !drop || end <= start {
            break;
        }
        end -= 1;
    }
    let scheme_len = SCHEMES.iter().find(|s| chars[start..].iter().collect::<String>().starts_with(*s)).map_or(0, |s| s.len());
    if end + 1 - start <= scheme_len || i > end {
        return None;
    }
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(text: &str, cols: usize) -> Term {
        let mut t = Term::new(cols, 5, 100);
        t.feed(text.as_bytes());
        t
    }

    #[test]
    fn selects_cells_words_and_lines() {
        let t = term("hello brave world\r\nsecond line", 40);
        let l0 = t.abs_line(0);
        let mut s = Selection::new(Point::new(l0, 2), Unit::Cell, &t);
        s.head = Point::new(l0, 8);
        assert_eq!(s.text(&t), "llo bra");
        let w = Selection::new(Point::new(l0, 8), Unit::Word, &t);
        assert_eq!(w.text(&t), "brave");
        let mut l = Selection::new(Point::new(l0, 3), Unit::Line, &t);
        l.head = Point::new(l0 + 1, 1);
        assert_eq!(l.text(&t), "hello brave world\nsecond line");
    }

    #[test]
    fn copies_wrapped_lines_as_one() {
        let t = term("abcdefghij", 4);
        let l0 = t.abs_line(0);
        let mut s = Selection::new(Point::new(l0, 0), Unit::Cell, &t);
        s.head = Point::new(l0 + 2, 3);
        assert_eq!(s.text(&t), "abcdefghij");
        let w = Selection::new(Point::new(l0 + 1, 1), Unit::Word, &t);
        assert_eq!(w.text(&t), "abcdefghij");
    }

    #[test]
    fn finds_text_across_wraps_and_cases() {
        let t = term("one Two\r\nthree two", 5);
        let q = Query { text: "two".into(), ..Query::default() };
        let m = find_all(&t, &q, 100).unwrap();
        assert_eq!(m.len(), 2);
        // "one Two" wraps after "one T": the match spans two rows.
        assert_eq!(m[0].start.line + 1, m[0].end.line);
        let q = Query { text: "two".into(), case_sensitive: true, ..Query::default() };
        assert_eq!(find_all(&t, &q, 100).unwrap().len(), 1);
        let q = Query { text: "t[wh]".into(), regex: true, ..Query::default() };
        assert_eq!(find_all(&t, &q, 100).unwrap().len(), 3);
        let q = Query { text: "(".into(), regex: true, ..Query::default() };
        assert!(find_all(&t, &q, 100).is_err());
    }

    #[test]
    fn finds_urls_in_text() {
        let chars: Vec<char> = "see (https://example.com/a_(b)), ok".chars().collect();
        let i = 10;
        let (a, b) = url_around(&chars, i).unwrap();
        assert_eq!(chars[a..=b].iter().collect::<String>(), "https://example.com/a_(b)");
        let chars: Vec<char> = "go to http://x.org.".chars().collect();
        let (a, b) = url_around(&chars, 8).unwrap();
        assert_eq!(chars[a..=b].iter().collect::<String>(), "http://x.org");
        let chars: Vec<char> = "plain words".chars().collect();
        assert!(url_around(&chars, 2).is_none());
    }

    #[test]
    fn finds_links_under_the_pointer() {
        let t = term("a \x1b]8;;https://lite.example/\x1b\\link\x1b]8;;\x1b\\ and https://b.example/x", 60);
        let l0 = t.abs_line(0);
        let (uri, a, b) = link_at(&t, Point::new(l0, 3)).unwrap();
        assert_eq!(uri, "https://lite.example/");
        assert_eq!((a.col, b.col), (2, 5));
        let (uri, _, _) = link_at(&t, Point::new(l0, 15)).unwrap();
        assert_eq!(uri, "https://b.example/x");
        assert!(link_at(&t, Point::new(l0, 0)).is_none());
    }
}
