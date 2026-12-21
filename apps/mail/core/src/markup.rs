//! The compose's text and what it sends.
//!
//! LiteAura's compose is a small rich-text editor in the browser
//! (`web/compose-html.js`). Lite has no web engine, so the compose is a text
//! area with light markup that the formatting bar writes for the user:
//!
//! | Markup | Becomes |
//! |---|---|
//! | `**bold**`, `*italic*` or `_italic_`, `++underline++`, `~~struck~~` | `<strong>`, `<em>`, `<u>`, `<s>` |
//! | `[text](https://...)`, a bare `https://...` or `mailto:` address | a link |
//! | lines starting `- ` (or `* `), `1. ` | bulleted and numbered lists |
//! | lines starting `> ` | a quote (`<blockquote type="cite">`), nested with `> > ` |
//! | a line `-- ` | the signature block, to the next blank line |
//! | a blank line | a new paragraph; a single line break is `<br>` |
//!
//! [`to_html`] makes the HTML part and [`to_plain`] its plain-text twin, so a
//! message is `multipart/alternative` as in LiteAura: quotes stay `> `, lists
//! `- ` and `1. `, a link keeps its address. [`from_html`] goes back the other
//! way for a draft or a server copy saved with HTML. The formatting bar's
//! edits ([`toggle_inline`], [`toggle_lines`], [`link`], [`clear`]) work on
//! the whole text and a selection, so the window applies them as one undo step.
//!
//! Also here, from `compose-html.js` and `recipients.js`: the address helpers
//! of the To, Cc and Bcc fields and the recipient suggestions.

use std::collections::HashMap;

use crate::html::{self, Token};

// ── HTML ─────────────────────────────────────────────────────

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// A link target the compose accepts (`http`, `https`, `mailto`, or a bare
/// domain made `https://`), or `None`.
pub fn safe_href(url: &str) -> Option<String> {
    let u = url.trim();
    let lower = u.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
        return Some(u.to_string());
    }
    // A bare domain typed in the link prompt.
    let (host, path) = match u.find('/') {
        Some(i) => (&u[..i], &u[i..]),
        None => (u, ""),
    };
    let ok_host = host.contains('.')
        && host.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '-' || c == '_')
        && host.rsplit('.').next().map(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())).unwrap_or(false);
    if ok_host && !path.contains(char::is_whitespace) && !u.is_empty() {
        return Some(format!("https://{u}"));
    }
    if !u.contains(char::is_whitespace) && u.contains('@') && !u.contains('/') && u.split('@').count() == 2 {
        return Some(format!("mailto:{u}"));
    }
    None
}

/// One block of the compose text.
#[derive(Debug, Clone, PartialEq)]
enum Blk {
    Para(Vec<String>),
    List { ordered: bool, items: Vec<String> },
    Quote(Vec<Blk>),
    Signature(Vec<String>),
}

fn quote_depth_strip(line: &str) -> Option<&str> {
    let t = line.strip_prefix('>')?;
    Some(t.strip_prefix(' ').unwrap_or(t))
}

fn list_item(line: &str) -> Option<(bool, &str)> {
    if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).or_else(|| line.strip_prefix("• ")) {
        return Some((false, rest));
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && digits < 4 {
        if let Some(rest) = line[digits..].strip_prefix(". ").or_else(|| line[digits..].strip_prefix(") ")) {
            return Some((true, rest));
        }
    }
    None
}

fn blocks(lines: &[&str]) -> Vec<Blk> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        if quote_depth_strip(line).is_some() {
            let mut inner = Vec::new();
            while i < lines.len() {
                match quote_depth_strip(lines[i]) {
                    Some(rest) => inner.push(rest),
                    None => break,
                }
                i += 1;
            }
            out.push(Blk::Quote(blocks(&inner)));
            continue;
        }
        if line == "-- " || line == "--" {
            let mut sig = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim().is_empty() {
                sig.push(lines[i].to_string());
                i += 1;
            }
            out.push(Blk::Signature(sig));
            continue;
        }
        if let Some((ordered, _)) = list_item(line) {
            let mut items = Vec::new();
            while i < lines.len() {
                match list_item(lines[i]) {
                    Some((o, rest)) if o == ordered => items.push(rest.to_string()),
                    _ => break,
                }
                i += 1;
            }
            out.push(Blk::List { ordered, items });
            continue;
        }
        let mut para = Vec::new();
        while i < lines.len() {
            let l = lines[i];
            if l.trim().is_empty() || quote_depth_strip(l).is_some() || list_item(l).is_some() || l == "-- " || l == "--" {
                break;
            }
            para.push(l.to_string());
            i += 1;
        }
        out.push(Blk::Para(para));
    }
    out
}

/// One inline piece of a line.
#[derive(Debug, Clone, PartialEq)]
enum Inline {
    Text(String),
    /// `**`, `*`, `_`, `++`, `~~` or `` ` `` opening or closing.
    Mark(&'static str, bool),
    Link { text: String, href: String },
}

const MARKS: &[(&str, &str)] = &[("**", "strong"), ("++", "u"), ("~~", "s"), ("*", "em"), ("_", "em"), ("`", "code")];

fn is_word(c: Option<char>) -> bool {
    c.map(|c| c.is_alphanumeric()).unwrap_or(false)
}

/// The inline pieces of `s`: emphasis markers that have a partner on the
/// same line, links, and text.
fn inlines(s: &str) -> Vec<Inline> {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let at = |i: usize| chars.get(i).map(|c| c.1);
    let mut out: Vec<Inline> = Vec::new();
    let mut open: Vec<&'static str> = Vec::new();
    let mut buf = String::new();
    let mut i = 0;
    let flush = |buf: &mut String, out: &mut Vec<Inline>| {
        if !buf.is_empty() {
            out.push(Inline::Text(std::mem::take(buf)));
        }
    };
    while i < chars.len() {
        let (b, c) = chars[i];
        let rest = &s[b..];
        // [text](href)
        if c == '[' {
            if let Some(close) = rest.find("](") {
                if let Some(end) = rest[close + 2..].find(')') {
                    let text = &rest[1..close];
                    let href = &rest[close + 2..close + 2 + end];
                    if let Some(h) = safe_href(href).filter(|_| !text.contains('\n')) {
                        flush(&mut buf, &mut out);
                        out.push(Inline::Link { text: text.to_string(), href: h });
                        let stop = b + close + 2 + end + 1;
                        while i < chars.len() && chars[i].0 < stop {
                            i += 1;
                        }
                        continue;
                    }
                }
            }
        }
        // Bare addresses.
        let lower = rest.get(..8).unwrap_or(rest).to_ascii_lowercase();
        if (lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")) && !is_word(i.checked_sub(1).and_then(at)) {
            let len = rest.find(|ch: char| ch.is_whitespace() || ch == '<' || ch == '>' || ch == '"').unwrap_or(rest.len());
            let mut url = &rest[..len];
            while url.ends_with(['.', ',', ';', ':', '!', '?', ')']) {
                url = &url[..url.len() - 1];
            }
            flush(&mut buf, &mut out);
            out.push(Inline::Link { text: url.trim_start_matches("mailto:").to_string(), href: url.to_string() });
            let stop = b + url.len();
            while i < chars.len() && chars[i].0 < stop {
                i += 1;
            }
            continue;
        }
        let mut matched = false;
        for (m, _) in MARKS {
            if !rest.starts_with(m) {
                continue;
            }
            let n = m.chars().count();
            let before = i.checked_sub(1).and_then(at);
            let after = at(i + n);
            if open.last() == Some(m) {
                // Closing: not after a space.
                if before.map(|c| !c.is_whitespace()).unwrap_or(false) && !(*m == "_" && is_word(after)) {
                    flush(&mut buf, &mut out);
                    open.pop();
                    out.push(Inline::Mark(m, false));
                    i += n;
                    matched = true;
                }
                break;
            }
            // Opening: before a non-space and with a partner further on.
            let opens = after.map(|c| !c.is_whitespace()).unwrap_or(false) && !(*m == "_" && is_word(before)) && !open.contains(m);
            if opens && rest[m.len()..].contains(m) {
                flush(&mut buf, &mut out);
                open.push(m);
                out.push(Inline::Mark(m, true));
                i += n;
                matched = true;
            }
            break;
        }
        if matched {
            continue;
        }
        buf.push(c);
        i += 1;
    }
    flush(&mut buf, &mut out);
    // Markers left open become text again.
    while let Some(m) = open.pop() {
        if let Some(pos) = out.iter().rposition(|x| *x == Inline::Mark(m, true)) {
            out[pos] = Inline::Text(m.to_string());
        }
    }
    out
}

fn inline_html(s: &str) -> String {
    let mut out = String::new();
    for p in inlines(s) {
        match p {
            Inline::Text(t) => out.push_str(&escape(&t)),
            Inline::Mark(m, open) => {
                let tag = MARKS.iter().find(|(k, _)| *k == m).map(|(_, t)| *t).unwrap_or("span");
                out.push_str(if open { "<" } else { "</" });
                out.push_str(tag);
                out.push('>');
            }
            Inline::Link { text, href } => {
                out.push_str(&format!("<a href=\"{}\">{}</a>", escape(&href), escape(&text)));
            }
        }
    }
    out
}

fn inline_plain(s: &str) -> String {
    let mut out = String::new();
    for p in inlines(s) {
        match p {
            Inline::Text(t) => out.push_str(&t),
            Inline::Mark(..) => {}
            Inline::Link { text, href } => {
                let shown = href.strip_prefix("mailto:").unwrap_or(&href);
                out.push_str(&text);
                if shown != text {
                    out.push_str(&format!(" <{shown}>"));
                }
            }
        }
    }
    out
}

fn blocks_html(bs: &[Blk], out: &mut String) {
    for b in bs {
        match b {
            Blk::Para(lines) => {
                out.push_str("<p>");
                out.push_str(&lines.iter().map(|l| inline_html(l)).collect::<Vec<_>>().join("<br>"));
                out.push_str("</p>");
            }
            Blk::List { ordered, items } => {
                let tag = if *ordered { "ol" } else { "ul" };
                out.push_str(&format!("<{tag}>"));
                for it in items {
                    out.push_str("<li>");
                    out.push_str(&inline_html(it));
                    out.push_str("</li>");
                }
                out.push_str(&format!("</{tag}>"));
            }
            Blk::Quote(inner) => {
                out.push_str("<blockquote type=\"cite\">");
                blocks_html(inner, out);
                out.push_str("</blockquote>");
            }
            Blk::Signature(lines) => {
                out.push_str("<div class=\"mail-signature\">-- <br>");
                out.push_str(&lines.iter().map(|l| inline_html(l)).collect::<Vec<_>>().join("<br>"));
                out.push_str("</div>");
            }
        }
    }
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// The HTML part of a message written in the compose ("" for a blank text).
pub fn to_html(text: &str) -> String {
    let text = normalize(text);
    if text.trim().is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = String::new();
    blocks_html(&blocks(&lines), &mut out);
    out
}

/// The plain-text twin: the text with its emphasis markers dropped and links
/// written `text <address>`; quotes, lists and the signature stay as typed.
pub fn to_plain(text: &str) -> String {
    let text = normalize(text);
    let mut out: Vec<String> = Vec::new();
    for line in text.split('\n') {
        if line == "-- " {
            out.push(line.to_string());
            continue;
        }
        // The structure prefix stays, the rest loses its markers.
        let mut prefix = String::new();
        let mut rest = line;
        while let Some(r) = quote_depth_strip(rest) {
            prefix.push_str("> ");
            rest = r;
        }
        if let Some((_, item)) = list_item(rest) {
            let marker_len = rest.len() - item.len();
            prefix.push_str(&rest[..marker_len]);
            rest = item;
        }
        let l = format!("{prefix}{}", inline_plain(rest));
        out.push(l.trim_end().to_string());
    }
    while out.last().map(|l| l.is_empty()).unwrap_or(false) {
        out.pop();
    }
    while out.first().map(|l| l.is_empty()).unwrap_or(false) {
        out.remove(0);
    }
    out.join("\n")
}

/// Whether the text uses any markup worth an HTML part (plain text with no
/// emphasis, link, list or quote is sent as text alone).
pub fn has_markup(text: &str) -> bool {
    let text = normalize(text);
    text.split('\n').any(|l| quote_depth_strip(l).is_some() || list_item(l).is_some())
        || text.split('\n').any(|l| inlines(l).iter().any(|p| !matches!(p, Inline::Text(_))))
}

/// Lines being written by [`from_html`].
#[derive(Default)]
struct LineOut {
    lines: Vec<String>,
    cur: String,
    open: bool,
    /// A blank line is due before the next text, with this prefix.
    blank: Option<String>,
    prefix: Vec<&'static str>,
}

impl LineOut {
    fn prefix(&self) -> String {
        self.prefix.concat()
    }
    fn text(&mut self, s: &str) {
        if !self.open {
            if let Some(p) = self.blank.take() {
                if !self.lines.is_empty() {
                    self.lines.push(p.trim_end().to_string());
                }
            }
            self.cur = self.prefix();
            self.open = true;
        }
        self.cur.push_str(s);
    }
    fn end_line(&mut self) {
        if self.open {
            self.lines.push(std::mem::take(&mut self.cur));
            self.open = false;
        }
    }
    fn line_break(&mut self) {
        if self.open {
            self.end_line();
        } else {
            let p = self.prefix();
            self.lines.push(p.trim_end().to_string());
        }
    }
    fn para(&mut self) {
        self.end_line();
        if self.blank.is_none() {
            self.blank = Some(self.prefix());
        }
    }
}

/// Compose markup from HTML (a draft saved with HTML, a server copy): the
/// same vocabulary back; anything else keeps its text.
pub fn from_html(src: &str) -> String {
    let mut o = LineOut::default();
    let mut lists: Vec<Option<u32>> = Vec::new();
    // Open links: the address and where the link text starts (line, byte).
    let mut links: Vec<Option<(String, usize, usize)>> = Vec::new();
    let mut skip = 0usize;
    for tok in html::tokenize(src) {
        match tok {
            Token::Start { name, attrs, self_closing } => {
                if skip > 0 {
                    if !self_closing && !html::is_void(&name) {
                        skip += 1;
                    }
                    continue;
                }
                match name.as_str() {
                    "script" | "style" | "head" | "title" | "img" | "svg" | "iframe" | "object" | "template" => {
                        if !self_closing && !html::is_void(&name) {
                            skip = 1;
                        }
                    }
                    "br" => o.line_break(),
                    "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "pre" | "table" => o.para(),
                    "div" | "tr" => o.end_line(),
                    "blockquote" => {
                        o.para();
                        o.prefix.push("> ");
                    }
                    "ul" | "ol" => {
                        if lists.is_empty() {
                            o.para();
                        } else {
                            o.end_line();
                        }
                        lists.push(if name == "ol" { Some(0) } else { None });
                    }
                    "li" => {
                        o.end_line();
                        let marker = match lists.last_mut() {
                            Some(Some(n)) => {
                                *n += 1;
                                format!("{n}. ")
                            }
                            _ => "- ".to_string(),
                        };
                        o.text(&marker);
                    }
                    "strong" | "b" => o.text("**"),
                    "em" | "i" => o.text("*"),
                    "u" => o.text("++"),
                    "s" | "strike" | "del" => o.text("~~"),
                    "code" => o.text("`"),
                    "a" => {
                        let href = html::attr(&attrs, "href").and_then(safe_href);
                        links.push(href.map(|h| {
                            o.text("");
                            (h, o.lines.len(), o.cur.len())
                        }));
                    }
                    _ => {}
                }
            }
            Token::End { name } => {
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                match name.as_str() {
                    "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "pre" | "table" => o.para(),
                    "div" | "tr" | "li" => o.end_line(),
                    "blockquote" => {
                        o.end_line();
                        o.prefix.pop();
                        o.blank = Some(o.prefix());
                    }
                    "ul" | "ol" => {
                        lists.pop();
                        if lists.is_empty() {
                            o.para();
                        }
                    }
                    "strong" | "b" => o.text("**"),
                    "em" | "i" => o.text("*"),
                    "u" => o.text("++"),
                    "s" | "strike" | "del" => o.text("~~"),
                    "code" => o.text("`"),
                    "a" => {
                        if let Some(Some((href, line, start))) = links.pop() {
                            if o.open && o.lines.len() == line && start <= o.cur.len() {
                                let label = o.cur[start..].to_string();
                                if label.trim().is_empty() || label == href || format!("mailto:{label}") == href {
                                    o.cur.truncate(start);
                                    o.cur.push_str(&href);
                                } else {
                                    o.cur.insert(start, '[');
                                    o.cur.push_str(&format!("]({href})"));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Token::Text(t) => {
                if skip > 0 {
                    continue;
                }
                let mut s = String::new();
                let mut space = !o.open || o.cur.ends_with(' ') || o.cur == o.prefix();
                for c in t.chars() {
                    if c.is_whitespace() {
                        if !space {
                            s.push(' ');
                            space = true;
                        }
                    } else {
                        s.push(c);
                        space = false;
                    }
                }
                if !s.is_empty() {
                    o.text(&s);
                }
            }
        }
    }
    o.end_line();
    // Tidy: no trailing spaces, at most one blank line, none at the ends.
    let blank_like = |x: &str| x.chars().all(|c| c == '>' || c == ' ');
    let mut lines: Vec<String> = Vec::new();
    for l in o.lines {
        let l = if l == "-- " { l } else { l.trim_end().to_string() };
        if blank_like(&l) && lines.last().map(|p| blank_like(p)).unwrap_or(true) {
            continue;
        }
        lines.push(l);
    }
    while lines.last().map(|l| blank_like(l)).unwrap_or(false) {
        lines.pop();
    }
    lines.join("\n")
}

// ── the formatting bar ───────────────────────────────────────

/// A text and its selection (byte offsets) after an edit.
pub type Edit = (String, (usize, usize));

fn floor(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Bold, italic, underline or strike on the selection (`**`, `*`, `++`,
/// `~~`): wraps it, or unwraps it when it is already wrapped. With no
/// selection the markers go around the word under the cursor, or in pairs
/// with the cursor between them.
pub fn toggle_inline(text: &str, sel: (usize, usize), marker: &str) -> Edit {
    let (mut a, mut b) = (floor(text, sel.0.min(sel.1)), floor(text, sel.0.max(sel.1)));
    if a == b {
        // The word under the cursor.
        let start = text[..a].rfind(|c: char| !c.is_alphanumeric()).map(|i| i + text[i..].chars().next().map(char::len_utf8).unwrap_or(1)).unwrap_or(0);
        let end = text[a..].find(|c: char| !c.is_alphanumeric()).map(|i| a + i).unwrap_or(text.len());
        if start < end {
            a = start;
            b = end;
        }
    }
    let m = marker.len();
    // Already wrapped, outside or inside the selection: unwrap.
    if a >= m && text[..a].ends_with(marker) && text[b..].starts_with(marker) {
        let mut s = String::with_capacity(text.len());
        s.push_str(&text[..a - m]);
        s.push_str(&text[a..b]);
        s.push_str(&text[b + m..]);
        return (s, (a - m, b - m));
    }
    if b - a >= 2 * m && text[a..b].starts_with(marker) && text[a..b].ends_with(marker) {
        let mut s = String::with_capacity(text.len());
        s.push_str(&text[..a]);
        s.push_str(&text[a + m..b - m]);
        s.push_str(&text[b..]);
        return (s, (a, b - 2 * m));
    }
    // Spaces at the selection's ends stay outside the markers.
    while a < b && text[a..].starts_with(char::is_whitespace) {
        a += text[a..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    while b > a && text[..b].ends_with(char::is_whitespace) {
        b -= text[..b].chars().next_back().map(char::len_utf8).unwrap_or(1);
    }
    let mut s = String::with_capacity(text.len() + 2 * m);
    s.push_str(&text[..a]);
    s.push_str(marker);
    s.push_str(&text[a..b]);
    s.push_str(marker);
    s.push_str(&text[b..]);
    (s, (a + m, b + m))
}

/// What a line-level button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Bullets,
    Numbers,
    Quote,
}

fn line_bounds(text: &str, a: usize, b: usize) -> (usize, usize) {
    let start = text[..a].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = text[b..].find('\n').map(|i| b + i).unwrap_or(text.len());
    (start, end)
}

/// Bulleted list, numbered list or quote on the lines the selection touches:
/// added, or taken away when every line already has it.
pub fn toggle_lines(text: &str, sel: (usize, usize), kind: LineKind) -> Edit {
    let (a, b) = (floor(text, sel.0.min(sel.1)), floor(text, sel.0.max(sel.1)));
    let (start, end) = line_bounds(text, a, b);
    let lines: Vec<&str> = text[start..end].split('\n').collect();
    let has = |l: &str| match kind {
        LineKind::Bullets => matches!(list_item(l), Some((false, _))),
        LineKind::Numbers => matches!(list_item(l), Some((true, _))),
        LineKind::Quote => quote_depth_strip(l).is_some(),
    };
    let all = lines.iter().filter(|l| !l.trim().is_empty()).all(|l| has(l)) && lines.iter().any(|l| !l.trim().is_empty());
    let mut n = 0;
    let new: Vec<String> = lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() && kind != LineKind::Quote {
                return l.to_string();
            }
            if all {
                return match kind {
                    LineKind::Quote => quote_depth_strip(l).unwrap_or(l).to_string(),
                    _ => list_item(l).map(|(_, r)| r.to_string()).unwrap_or_else(|| l.to_string()),
                };
            }
            // A list item of the other kind changes kind.
            let body = match kind {
                LineKind::Quote => *l,
                _ => list_item(l).map(|(_, r)| r).unwrap_or(l),
            };
            match kind {
                LineKind::Bullets => format!("- {body}"),
                LineKind::Numbers => {
                    n += 1;
                    format!("{n}. {body}")
                }
                LineKind::Quote => {
                    if body.is_empty() {
                        ">".to_string()
                    } else {
                        format!("> {body}")
                    }
                }
            }
        })
        .collect();
    let block = new.join("\n");
    let s = format!("{}{}{}", &text[..start], block, &text[end..]);
    let cursor = start + block.len();
    if a == b {
        (s, (cursor, cursor))
    } else {
        (s, (start, cursor))
    }
}

/// A link on the selection (or the address itself when nothing is
/// selected). `None` when the address is not one the compose accepts.
pub fn link(text: &str, sel: (usize, usize), url: &str) -> Option<Edit> {
    let href = safe_href(url)?;
    let (a, b) = (floor(text, sel.0.min(sel.1)), floor(text, sel.0.max(sel.1)));
    let label = &text[a..b];
    let inserted = if label.trim().is_empty() { href.trim_start_matches("mailto:").to_string() } else { format!("[{label}]({href})") };
    let s = format!("{}{}{}", &text[..a], inserted, &text[b..]);
    let end = a + inserted.len();
    Some((s, (end, end)))
}

/// Clear formatting: the selection (or the line under the cursor) loses its
/// emphasis markers and its links keep only their text.
pub fn clear(text: &str, sel: (usize, usize)) -> Edit {
    let (mut a, mut b) = (floor(text, sel.0.min(sel.1)), floor(text, sel.0.max(sel.1)));
    if a == b {
        let (s, e) = line_bounds(text, a, b);
        a = s;
        b = e;
    }
    let mut cleaned = String::new();
    for (i, line) in text[a..b].split('\n').enumerate() {
        if i > 0 {
            cleaned.push('\n');
        }
        for p in inlines(line) {
            match p {
                Inline::Text(t) => cleaned.push_str(&t),
                Inline::Mark(..) => {}
                Inline::Link { text, .. } => cleaned.push_str(&text),
            }
        }
    }
    let s = format!("{}{}{}", &text[..a], cleaned, &text[b..]);
    (s, (a, a + cleaned.len()))
}

// ── starting texts (compose-html.js) ─────────────────────────

/// The signature block a compose starts with (`-- ` is the usual separator).
pub fn signature_block(text: &str, html: &str) -> String {
    let body = if text.trim().is_empty() && !html.trim().is_empty() { from_html(html) } else { normalize(text).trim().to_string() };
    if body.trim().is_empty() {
        return String::new();
    }
    // A blank line inside would end the block: keep it together.
    let body: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
    format!("-- \n{}", body.join("\n"))
}

/// The quoted original under a reply: the header line, then the text with
/// every line quoted.
pub fn quote_block(header: &str, original: &str) -> String {
    let quoted: Vec<String> = normalize(original).trim_end().split('\n').map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect();
    format!("{header}\n{}", quoted.join("\n"))
}

/// The forwarded original: a title line, the header rows, then the text.
pub fn forward_block(title: &str, rows: &[(&str, &str)], original: &str) -> String {
    let mut out = format!("{title}\n");
    for (k, v) in rows.iter().filter(|(_, v)| !v.is_empty()) {
        out.push_str(&format!("{k}: {v}\n"));
    }
    out.push('\n');
    out.push_str(normalize(original).trim_end());
    out
}

/// The compose's starting text: room to write, the signature, the quote; and
/// where the cursor goes (the top).
pub fn initial_body(body: &str, signature: &str, quote: &str) -> String {
    let mut parts = vec![if body.is_empty() { String::new() } else { body.to_string() }];
    if !signature.is_empty() {
        parts.push(signature.to_string());
    }
    if !quote.is_empty() {
        parts.push(quote.to_string());
    }
    parts.join("\n\n")
}

// ── addresses (compose-html.js, recipients.js) ───────────────

/// Addresses typed in a field, split on commas and semicolons outside quotes.
pub fn parse_addresses(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut angle = false;
    for ch in value.chars() {
        match ch {
            '"' => quoted = !quoted,
            '<' => angle = true,
            '>' => angle = false,
            _ => {}
        }
        if !quoted && !angle && (ch == ',' || ch == ';') {
            out.push(std::mem::take(&mut cur));
            continue;
        }
        cur.push(ch);
    }
    out.push(cur);
    out.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// The bare address of `Name <a@b>`, lower-case, for comparisons.
pub fn bare_address(value: &str) -> String {
    let s = value.trim();
    let inner = match (s.rfind('<'), s.rfind('>')) {
        (Some(a), Some(b)) if a < b => &s[a + 1..b],
        _ => s,
    };
    inner.trim().to_lowercase()
}

/// Whether an address looks deliverable (`x@y.z`, one `@`, no spaces).
pub fn looks_like_address(value: &str) -> bool {
    let a = bare_address(value);
    let mut parts = a.split('@');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(l), Some(d), None) => !l.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && !a.contains(char::is_whitespace),
        _ => false,
    }
}

/// Addresses once each (by bare address), minus the excluded ones.
pub fn dedupe_addresses(list: &[String], exclude: &[String]) -> Vec<String> {
    let skip: std::collections::HashSet<String> = exclude.iter().map(|a| bare_address(a)).collect();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for a in list {
        let k = bare_address(a);
        if k.is_empty() || skip.contains(&k) || !seen.insert(k) {
            continue;
        }
        out.push(a.trim().to_string());
    }
    out
}

/// Lower case without accents, for matching.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        out.push(match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ą' | 'ă' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'ď' | 'đ' => 'd',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' | 'ė' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' => 'i',
            'ł' | 'ľ' | 'ĺ' | 'ļ' => 'l',
            'ñ' | 'ń' | 'ň' | 'ņ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ř' | 'ŕ' => 'r',
            'ś' | 'š' | 'ş' | 'ș' => 's',
            'ť' | 'ţ' | 'ț' => 't',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ų' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            other => other,
        });
    }
    out
}

/// The address being typed: `(start, end, text)` of the part between the
/// separators around the caret (a byte offset).
pub fn current_token(value: &str, caret: usize) -> (usize, usize, String) {
    let at = floor(value, caret);
    let start = value[..at].rfind([',', ';']).map(|i| i + 1).unwrap_or(0);
    let end = value[at..].find([',', ';']).map(|i| at + i).unwrap_or(value.len());
    (start, end, value[start..end].trim().to_string())
}

/// `Name <email>`; the name loses separators, quotes and brackets (the field
/// is split at commas and semicolons).
pub fn format_address(name: &str, email: &str) -> String {
    let addr = email.trim();
    let n: String = name.chars().map(|c| if "\r\n<>\",;\\".contains(c) { ' ' } else { c }).collect();
    let n = n.split_whitespace().collect::<Vec<_>>().join(" ");
    if n.is_empty() || fold(&n) == fold(addr) {
        addr.to_string()
    } else {
        format!("{n} <{addr}>")
    }
}

/// The field after a pick: the token under the caret becomes `address, `.
pub fn replace_token(value: &str, caret: usize, address: &str) -> (String, usize) {
    let (start, end, _) = current_token(value, caret);
    let before = value[..start].trim_end();
    let after = value[end..].trim_start_matches([',', ';']).trim();
    let head = if before.is_empty() { String::new() } else { format!("{before} ") };
    let inserted = format!("{head}{address}, ");
    (format!("{inserted}{after}"), inserted.len())
}

/// The bare, lower-case addresses already in a field.
pub fn addresses_in(value: &str) -> Vec<String> {
    parse_addresses(value).iter().map(|p| bare_address(p)).filter(|a| a.contains('@')).collect()
}

/// Every query word appears in the name or the address.
pub fn matches(query: &str, name: &str, email: &str) -> bool {
    let hay = format!("{} {}", fold(name), fold(email));
    fold(query).split_whitespace().all(|w| hay.contains(w))
}

/// A suggested recipient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub name: String,
    pub email: String,
    /// The contact's label for the address (`work`, `home`), or "".
    pub label: String,
    pub favorite: bool,
    /// From the address book (`true`) or from mail seen in this window.
    pub contact: bool,
}

/// Addresses seen in this window's mail (senders of loaded rows, recipients
/// of opened and sent mail), most used first. Kept in memory while the
/// window runs, so a suggestion costs no query.
#[derive(Debug, Default)]
pub struct AddressBook {
    book: HashMap<String, (String, String, u32)>,
    max: usize,
}

impl AddressBook {
    pub fn new(max: usize) -> Self {
        AddressBook { book: HashMap::new(), max }
    }

    pub fn len(&self) -> usize {
        self.book.len()
    }

    pub fn is_empty(&self) -> bool {
        self.book.is_empty()
    }

    pub fn add(&mut self, name: &str, email: &str, weight: u32) {
        let addr = email.trim();
        let ok = addr.split('@').count() == 2 && !addr.starts_with('@') && !addr.ends_with('@') && !addr.contains([' ', '<', '>']);
        if !ok {
            return;
        }
        let k = addr.to_lowercase();
        if let Some(e) = self.book.get_mut(&k) {
            e.2 += weight;
            if e.0.is_empty() && !name.trim().is_empty() {
                e.0 = name.trim().to_string();
            }
            return;
        }
        if self.book.len() >= self.max.max(1) {
            return;
        }
        self.book.insert(k, (name.trim().to_string(), addr.to_string(), weight));
    }

    /// `Name <email>` or `email` (one, or a list separated by commas).
    pub fn add_any(&mut self, value: &str, weight: u32) {
        for part in parse_addresses(value) {
            let p = part.trim();
            match (p.rfind('<'), p.rfind('>')) {
                (Some(a), Some(b)) if a < b => {
                    let name = p[..a].trim().trim_matches('"').trim();
                    self.add(name, &p[a + 1..b], weight);
                }
                _ => self.add("", p, weight),
            }
        }
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<Suggestion> {
        let mut hits: Vec<&(String, String, u32)> = self.book.values().filter(|e| matches(query, &e.0, &e.1)).collect();
        hits.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
        hits.into_iter()
            .take(limit)
            .map(|e| Suggestion { name: e.0.clone(), email: e.1.clone(), label: String::new(), favorite: false, contact: false })
            .collect()
    }
}

/// The suggestion list: contacts first, then seen addresses; one row per
/// address, without those already in the field.
pub fn merge_suggestions(contacts: Vec<Suggestion>, seen: Vec<Suggestion>, exclude: &[String], limit: usize) -> Vec<Suggestion> {
    let mut skip: std::collections::HashSet<String> = exclude.iter().map(|a| a.to_lowercase()).collect();
    let mut out = Vec::new();
    for s in contacts.into_iter().chain(seen) {
        let k = s.email.trim().to_lowercase();
        if k.is_empty() || !skip.insert(k) {
            continue;
        }
        out.push(s);
        if out.len() >= limit {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_becomes_html_with_a_plain_twin() {
        let src = "Hi **Ann**, see *this* and ++that++.\nNext line\n\n- one\n- [two](example.org)\n\n1. a\n2. b\n\n> quoted\n> > deeper\n\n-- \nSam\nACME";
        let h = to_html(src);
        assert_eq!(
            h,
            "<p>Hi <strong>Ann</strong>, see <em>this</em> and <u>that</u>.<br>Next line</p>\
             <ul><li>one</li><li><a href=\"https://example.org\">two</a></li></ul>\
             <ol><li>a</li><li>b</li></ol>\
             <blockquote type=\"cite\"><p>quoted</p><blockquote type=\"cite\"><p>deeper</p></blockquote></blockquote>\
             <div class=\"mail-signature\">-- <br>Sam<br>ACME</div>"
        );
        let p = to_plain(src);
        assert_eq!(p, "Hi Ann, see this and that.\nNext line\n\n- one\n- two <https://example.org>\n\n1. a\n2. b\n\n> quoted\n> > deeper\n\n-- \nSam\nACME");
    }

    #[test]
    fn plain_text_stays_plain_and_html_is_escaped() {
        assert!(!has_markup("Hello,\nsee you at 10.\n\nSam"));
        assert!(has_markup("a **b**"));
        assert_eq!(to_html("a < b & \"c\""), "<p>a &lt; b &amp; &quot;c&quot;</p>");
        // Lone markers and snake_case are text.
        assert_eq!(to_html("2 * 3 = 6, file_name_here"), "<p>2 * 3 = 6, file_name_here</p>");
        assert_eq!(to_html("go to https://x.org/a."), "<p>go to <a href=\"https://x.org/a\">https://x.org/a</a>.</p>");
        assert_eq!(to_html(""), "");
        assert_eq!(to_html("[bad](javascript:alert(1))"), "<p>[bad](javascript:alert(1))</p>");
    }

    #[test]
    fn html_comes_back_as_markup() {
        let h = "<p>Hi <strong>Ann</strong>, <a href=\"https://x.org\">site</a></p><ul><li>one</li><li>two</li></ul><blockquote type=\"cite\"><p>old</p></blockquote>";
        let m = from_html(h);
        assert_eq!(m, "Hi **Ann**, [site](https://x.org)\n\n- one\n- two\n\n> old");
        assert_eq!(to_html(&from_html(&to_html("a **b**\n\n- c"))), to_html("a **b**\n\n- c"));
        assert_eq!(from_html("<script>x</script><p>a<br>b</p>"), "a\nb");
    }

    #[test]
    fn the_bar_toggles_markers_and_lines() {
        let (s, sel) = toggle_inline("say hello now", (4, 9), "**");
        assert_eq!(s, "say **hello** now");
        assert_eq!(sel, (6, 11));
        let (s, sel) = toggle_inline(&s, sel, "**");
        assert_eq!(s, "say hello now");
        assert_eq!(sel, (4, 9));
        // The word under the cursor.
        assert_eq!(toggle_inline("say hello", (6, 6), "*").0, "say *hello*");
        let (s, _) = toggle_lines("one\ntwo", (0, 7), LineKind::Bullets);
        assert_eq!(s, "- one\n- two");
        let (s, _) = toggle_lines(&s, (0, s.len()), LineKind::Numbers);
        assert_eq!(s, "1. one\n2. two");
        let (s, _) = toggle_lines(&s, (0, s.len()), LineKind::Numbers);
        assert_eq!(s, "one\ntwo");
        let (s, _) = toggle_lines("a\n\nb", (0, 4), LineKind::Quote);
        assert_eq!(s, "> a\n>\n> b");
        assert_eq!(link("see site", (4, 8), "x.org").unwrap().0, "see [site](https://x.org)");
        assert!(link("x", (0, 1), "javascript:1").is_none());
        assert_eq!(clear("**a** [b](https://x.org)", (0, 0)).0, "a b");
    }

    #[test]
    fn starting_texts_follow_liteaura() {
        let q = quote_block("On Mon, Ann wrote:", "one\n\ntwo\n");
        assert_eq!(q, "On Mon, Ann wrote:\n> one\n>\n> two");
        let sig = signature_block("Sam\n\nACME", "");
        assert_eq!(sig, "-- \nSam\nACME");
        let body = initial_body("", &sig, &q);
        assert!(body.starts_with("\n\n-- \nSam"));
        assert!(to_html(&body).contains("<blockquote type=\"cite\"><p>one</p><p>two</p></blockquote>"));
        let f = forward_block("Forwarded message", &[("From", "Ann"), ("Cc", "")], "hello");
        assert_eq!(f, "Forwarded message\nFrom: Ann\n\nhello");
    }

    #[test]
    fn addresses_split_dedupe_and_complete() {
        assert_eq!(parse_addresses("a@x.com; \"Doe, Jo\" <jo@x.com>, ,b@y.org"), vec!["a@x.com", "\"Doe, Jo\" <jo@x.com>", "b@y.org"]);
        assert_eq!(bare_address("Ann <ANN@X.com>"), "ann@x.com");
        assert_eq!(dedupe_addresses(&["Ann <a@x.com>".into(), "a@x.com".into(), "me@x.com".into()], &["ME@x.com".into()]), vec!["Ann <a@x.com>"]);
        assert!(looks_like_address("Ann <a@x.com>"));
        assert!(!looks_like_address("ann@"));
        assert_eq!(current_token("a@x.com, bo", 11), (8, 11, "bo".into()));
        let (v, caret) = replace_token("a@x.com, bo", 11, &format_address("Bob, Jr", "bob@x.com"));
        assert_eq!(v, "a@x.com, Bob Jr <bob@x.com>, ");
        assert_eq!(caret, v.len());
        assert_eq!(format_address("bob@x.com", "bob@x.com"), "bob@x.com");
        assert_eq!(addresses_in("Ann <a@x.com>, b@y.org, nope"), vec!["a@x.com", "b@y.org"]);
        assert!(matches("jose", "José Ruiz", "j@x.com"));
    }

    #[test]
    fn the_address_book_ranks_and_merges() {
        let mut b = AddressBook::new(10);
        b.add_any("Ann <ann@x.com>, bob@x.com", 1);
        b.add_any("ann@x.com", 2);
        b.add("", "not an address", 1);
        assert_eq!(b.len(), 2);
        let hits = b.search("", 5);
        assert_eq!(hits[0].email, "ann@x.com");
        assert_eq!(hits[0].name, "Ann");
        let c = vec![Suggestion { name: "Bob".into(), email: "BOB@x.com".into(), label: "work".into(), favorite: true, contact: true }];
        let merged = merge_suggestions(c, hits, &["ann@x.com".into()], 8);
        assert_eq!(merged.len(), 1);
        assert!(merged[0].contact);
    }
}
