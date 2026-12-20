//! Plain-text helpers over a note's markdown: hashtags, the derived title,
//! list excerpts, checklists and search terms. Pure functions, unit-tested
//! here; `web/markdown.js` mirrors the hashtag and checklist rules.

/// Longest tag kept, in characters.
pub const MAX_TAG_LEN: usize = 40;

/// Normalise one tag: drop a leading `#`, lowercase, keep letters, digits,
/// `_` and `-`. `None` when nothing usable is left or no letter is in it
/// (`#1` is a number, not a tag).
pub fn clean_tag(raw: &str) -> Option<String> {
    let t: String = raw
        .trim()
        .trim_start_matches('#')
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .flat_map(|c| c.to_lowercase())
        .take(MAX_TAG_LEN)
        .collect();
    let t = t.trim_matches('-').to_string();
    if t.is_empty() || !t.chars().any(|c| c.is_alphabetic()) {
        None
    } else {
        Some(t)
    }
}

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// May a `#` that follows `prev` start a tag? Not after a letter, digit,
/// `/`, `&` or another `#` (URL fragments, entities, headings).
fn tag_may_follow(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => c.is_whitespace() || "([{,;:!?\"'*_~>".contains(c),
    }
}

/// Visit every hashtag of `body` outside code (fenced blocks and inline code
/// spans): `f(byte_start, byte_end, tag)` where the range covers `#tag`.
fn for_each_hashtag(body: &str, mut f: impl FnMut(usize, usize, String)) {
    let mut offset = 0usize;
    let mut in_fence = false;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            offset += line.len();
            continue;
        }
        if !in_fence {
            let chars: Vec<(usize, char)> = line.char_indices().collect();
            let mut in_code = false;
            let mut i = 0;
            while i < chars.len() {
                let (pos, c) = chars[i];
                if c == '`' {
                    in_code = !in_code;
                    i += 1;
                    continue;
                }
                if c == '#' && !in_code {
                    let prev = if i == 0 { None } else { Some(chars[i - 1].1) };
                    if tag_may_follow(prev) {
                        let mut j = i + 1;
                        while j < chars.len() && is_tag_char(chars[j].1) {
                            j += 1;
                        }
                        if j > i + 1 {
                            let end = if j < chars.len() { chars[j].0 } else { line.len() };
                            let raw = &line[pos + 1..end];
                            if let Some(tag) = clean_tag(raw) {
                                f(offset + pos, offset + end, tag);
                            }
                            i = j;
                            continue;
                        }
                    }
                }
                i += 1;
            }
        }
        offset += line.len();
    }
}

/// The hashtags written in a note's body, lowercase, unique, in order.
pub fn parse_hashtags(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for_each_hashtag(body, |_, _, tag| {
        if !out.contains(&tag) {
            out.push(tag);
        }
    });
    out
}

/// Turn `#tag` back into plain `tag` in the body (removing a tag that was
/// written as a hashtag keeps the word, drops the tag).
pub fn unhash_tag(body: &str, tag: &str) -> String {
    let Some(tag) = clean_tag(tag) else { return body.to_string() };
    let mut cuts: Vec<usize> = Vec::new();
    for_each_hashtag(body, |start, _, t| {
        if t == tag {
            cuts.push(start);
        }
    });
    let mut out = body.to_string();
    for start in cuts.into_iter().rev() {
        out.remove(start);
    }
    out
}

/// Parse a list of tags given as a JSON array or a comma/space separated
/// string.
pub fn tags_from_value(v: Option<&serde_json::Value>) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |s: &str| {
        for part in s.split(|c: char| c == ',' || c.is_whitespace()) {
            if let Some(t) = clean_tag(part) {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
    };
    match v {
        Some(serde_json::Value::Array(items)) => {
            for it in items {
                if let Some(s) = it.as_str() {
                    push(s);
                }
            }
        }
        Some(serde_json::Value::String(s)) => push(s),
        _ => {}
    }
    out
}

/// Space-joined with a space on each side (the stored form), or "".
pub fn store_tags(tags: &[String]) -> String {
    if tags.is_empty() {
        String::new()
    } else {
        format!(" {} ", tags.join(" "))
    }
}

/// The stored form back to a list.
pub fn load_tags(stored: &str) -> Vec<String> {
    stored.split_whitespace().map(str::to_string).collect()
}

/// Every tag of a note: body hashtags, then extra tags, sorted, unique.
pub fn all_tags(body: &str, extra: &[String]) -> Vec<String> {
    let mut tags = parse_hashtags(body);
    for t in extra {
        if !tags.contains(t) {
            tags.push(t.clone());
        }
    }
    tags.sort();
    tags
}

/// Strip the markdown markers of one line for display.
pub fn plain_line(line: &str) -> String {
    let mut s = line.trim();
    s = s.trim_start_matches('#').trim_start();
    s = s.trim_start_matches('>').trim_start();
    for marker in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "- ", "* ", "+ "] {
        if let Some(rest) = s.strip_prefix(marker) {
            s = rest;
            break;
        }
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' | '_' | '`' | '~' => {}
            '!' if chars.peek() == Some(&'[') => {}
            '[' => {}
            ']' => {
                // `[text](url)`: keep the text, drop the url.
                if chars.peek() == Some(&'(') {
                    for c2 in chars.by_ref() {
                        if c2 == ')' {
                            break;
                        }
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out.trim().to_string()
}

/// The title shown for a note: its own title, else its first non-empty body
/// line without markdown, else "".
pub fn display_title(title: &str, body: &str) -> String {
    let t = title.trim();
    if !t.is_empty() {
        return t.chars().take(200).collect();
    }
    body.lines()
        .map(plain_line)
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(80).collect())
        .unwrap_or_default()
}

/// A short plain-text preview of the body for the list. When the note has
/// no title of its own the first line already is the title: skip it.
pub fn excerpt(title: &str, body: &str, max: usize) -> String {
    let mut lines = body.lines().map(plain_line).filter(|l| !l.is_empty());
    if title.trim().is_empty() {
        lines.next();
    }
    let mut out = String::new();
    for l in lines {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&l);
        if out.chars().count() >= max {
            break;
        }
    }
    truncate_chars(&out, max)
}

pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
    t = t.trim_end().to_string();
    t.push('…');
    t
}

/// A checklist line: `- [ ] text` / `* [x] text` (any indent).
/// Returns (is_done, text).
pub fn checklist_item(line: &str) -> Option<(bool, &str)> {
    let s = line.trim_start();
    let rest = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")).or_else(|| s.strip_prefix("+ "))?;
    let (done, text) = match rest.strip_prefix("[ ]") {
        Some(t) => (false, t),
        None => (true, rest.strip_prefix("[x]").or_else(|| rest.strip_prefix("[X]"))?),
    };
    if !(text.is_empty() || text.starts_with(' ')) {
        return None;
    }
    Some((done, text.trim()))
}

/// (done, total) checklist items of a body.
pub fn checklist_counts(body: &str) -> (usize, usize) {
    body.lines().filter_map(checklist_item).fold((0, 0), |(d, n), (done, _)| (d + usize::from(done), n + 1))
}

/// Set (or toggle, `done == None`) the checklist item chosen by `item`: its
/// 1-based number among the checklist items ("2"), or text it contains
/// (case-insensitive). Returns the new body and the item's text and state.
pub fn set_checklist(body: &str, item: &str, done: Option<bool>) -> Option<(String, String, bool)> {
    let lines: Vec<&str> = body.split('\n').collect();
    let items: Vec<(usize, bool, String)> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| checklist_item(l).map(|(d, t)| (i, d, t.to_string())))
        .collect();
    let item = item.trim();
    let pick = match item.parse::<usize>() {
        Ok(n) if n >= 1 && n <= items.len() => Some(&items[n - 1]),
        _ => {
            let needle = item.to_lowercase();
            items
                .iter()
                .find(|(_, _, t)| t.to_lowercase() == needle)
                .or_else(|| items.iter().find(|(_, _, t)| t.to_lowercase().contains(&needle)))
        }
    }?;
    let (idx, was, text) = pick.clone();
    let now = done.unwrap_or(!was);
    let line = lines[idx];
    let new_line = if now {
        line.replacen("[ ]", "[x]", 1)
    } else {
        line.replacen("[x]", "[ ]", 1).replacen("[X]", "[ ]", 1)
    };
    let mut out: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
    out[idx] = new_line;
    Some((out.join("\n"), text, now))
}

/// The words of a search query (quotes and FTS operators removed).
/// A word starting with `#` is a tag filter and is returned separately.
pub fn search_terms(q: &str) -> (Vec<String>, Vec<String>) {
    let mut words = Vec::new();
    let mut tags = Vec::new();
    for raw in q.split_whitespace() {
        if raw.starts_with('#') {
            if let Some(t) = clean_tag(raw) {
                tags.push(t);
            }
            continue;
        }
        let w: String = raw.chars().filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-' || *c == '\'' || *c == '.' || *c == '@').collect();
        let w = w.trim_matches(|c: char| !c.is_alphanumeric()).to_string();
        if !w.is_empty() {
            words.push(w);
        }
    }
    (words, tags)
}

/// An FTS5 MATCH expression for the words: every word as a quoted prefix
/// (`"word"*`), all of them required. `None` for no words.
pub fn fts_query(words: &[String]) -> Option<String> {
    if words.is_empty() {
        return None;
    }
    Some(words.iter().map(|w| format!("\"{}\"*", w.replace('"', ""))).collect::<Vec<_>>().join(" "))
}

/// A plain excerpt of `body` around the first word found (fallback search).
pub fn snippet_around(body: &str, words: &[String], max: usize) -> String {
    let plain: String = body.lines().map(plain_line).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    let lower = plain.to_lowercase();
    let hit = words.iter().filter_map(|w| lower.find(&w.to_lowercase())).min();
    match hit {
        None => truncate_chars(&plain, max),
        Some(byte) => {
            let char_pos = lower[..byte].chars().count();
            let start = char_pos.saturating_sub(max / 3);
            let tail: String = plain.chars().skip(start).collect();
            let mut s = truncate_chars(&tail, max);
            if start > 0 {
                s.insert(0, '…');
            }
            s
        }
    }
}

/// Split an imported markdown/text file into (title, body): a leading
/// `# Heading` becomes the title, else the file name without extension.
pub fn split_import(name: &str, text: &str) -> (String, String) {
    let text = text.replace("\r\n", "\n").trim_start_matches('\u{feff}').to_string();
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name).trim().to_string();
    let mut lines = text.lines();
    let first = lines.clone().find(|l| !l.trim().is_empty());
    if let Some(first) = first {
        let t = first.trim_start();
        if let Some(h) = t.strip_prefix("# ") {
            let pos = text.find(first).unwrap_or(0) + first.len();
            let rest = text[pos..].trim_start_matches('\n').to_string();
            let _ = lines.next();
            return (h.trim().to_string(), rest);
        }
    }
    (stem, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashtags_are_found_outside_code_and_urls() {
        let body = "# Heading\nBuy milk #shopping and #Idea-2.\nSee http://x.com/#frag and a&#39; \
                    `#notatag` ##double\n```\n#incode\n```\n(#paren) #1 #città";
        assert_eq!(parse_hashtags(body), vec!["shopping", "idea-2", "paren", "città"]);
    }

    #[test]
    fn heading_is_not_a_tag() {
        assert!(parse_hashtags("## Title\n#\n# x").is_empty());
    }

    #[test]
    fn unhash_keeps_the_word() {
        assert_eq!(unhash_tag("a #work b #Work `#work`", "work"), "a work b Work `#work`");
    }

    #[test]
    fn tags_from_array_or_string() {
        assert_eq!(tags_from_value(Some(&serde_json::json!(["#A", "b c"]))), vec!["a", "b", "c"]);
        assert_eq!(tags_from_value(Some(&serde_json::json!("x, #y"))), vec!["x", "y"]);
        assert!(tags_from_value(None).is_empty());
    }

    #[test]
    fn title_and_excerpt() {
        assert_eq!(display_title("", "\n## Groceries list\n- [ ] milk\n- eggs"), "Groceries list");
        assert_eq!(excerpt("", "## Groceries\n- [ ] milk\n- **eggs**", 50), "milk eggs");
        assert_eq!(excerpt("Mine", "first [link](http://a) line", 50), "first link line");
        assert_eq!(display_title(" Own ", "body"), "Own");
    }

    #[test]
    fn checklists() {
        let body = "x\n- [ ] milk\n  * [x] eggs\n- [] no\n- [ ]bad";
        assert_eq!(checklist_counts(body), (1, 2));
        let (b, text, done) = set_checklist(body, "MILK", None).unwrap();
        assert_eq!((text.as_str(), done), ("milk", true));
        assert!(b.contains("- [x] milk"));
        let (b2, _, done2) = set_checklist(&b, "2", Some(false)).unwrap();
        assert!(!done2);
        assert!(b2.contains("  * [ ] eggs"));
        assert!(set_checklist(body, "bread", None).is_none());
    }

    #[test]
    fn search_query_is_safe() {
        let (w, t) = search_terms("caffè \"OR\" NEAR( #Work x*");
        assert_eq!(w, vec!["caffè", "OR", "NEAR", "x"]);
        assert_eq!(t, vec!["work"]);
        assert_eq!(fts_query(&w).unwrap(), "\"caffè\"* \"OR\"* \"NEAR\"* \"x\"*");
        assert!(fts_query(&[]).is_none());
    }

    #[test]
    fn import_split() {
        assert_eq!(split_import("a.md", "# Trip\n\nday one"), ("Trip".into(), "day one".into()));
        assert_eq!(split_import("list.txt", "milk\neggs"), ("list".into(), "milk\neggs".into()));
    }

    #[test]
    fn snippet_finds_the_word() {
        let body = format!("{} needle {}", "a ".repeat(60), "b ".repeat(60));
        let s = snippet_around(&body, &["Needle".into()], 30);
        assert!(s.starts_with('…'));
        assert!(s.contains("needle"));
        assert!(s.chars().count() <= 31);
    }
}
