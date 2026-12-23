//! XML by position: the elements of a part with where each starts and ends, and edits
//! that replace byte ranges. What an edit does not touch stays as it was, byte by byte:
//! that is how a save keeps what the app does not know (`lite-word`'s `splice`).

use std::borrow::Cow;

pub const NONE: usize = usize::MAX;

#[derive(Clone, Debug)]
pub struct El {
    name: (usize, usize),
    pub parent: usize,
    /// The start tag, and the end tag (empty at the end of an empty element).
    pub open: (usize, usize),
    pub close: (usize, usize),
    /// The first element after this one's subtree.
    pub after: usize,
}

pub struct Xml<'a> {
    pub src: &'a str,
    pub els: Vec<El>,
}

impl<'a> Xml<'a> {
    /// The elements in document order; `None` when the tags do not pair up.
    pub fn parse(src: &'a str) -> Option<Xml<'a>> {
        let b = src.as_bytes();
        let mut els: Vec<El> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let mut i = 0;
        while let Some(lt) = src.get(i..)?.find('<').map(|p| p + i) {
            let rest = &src[lt..];
            if rest.starts_with("<!--") {
                i = lt + rest.find("-->")? + 3;
                continue;
            }
            if rest.starts_with("<![CDATA[") {
                i = lt + rest.find("]]>")? + 3;
                continue;
            }
            if rest.starts_with("<?") {
                i = lt + rest.find("?>")? + 2;
                continue;
            }
            // The end of the tag, quotes aside.
            let mut q = 0u8;
            let mut end = lt + 1;
            loop {
                match (*b.get(end)?, q) {
                    (c @ (b'"' | b'\''), 0) => q = c,
                    (c, _) if c == q && q != 0 => q = 0,
                    (b'>', 0) => break,
                    _ => {}
                }
                end += 1;
            }
            i = end + 1;
            if rest.starts_with("<!") {
                continue;
            }
            if b[lt + 1] == b'/' {
                let e = open.pop()?;
                if els[e].name_in(src) != src[lt + 2..end].trim() {
                    return None;
                }
                els[e].close = (lt, i);
                els[e].after = els.len();
                continue;
            }
            let name_end = src[lt + 1..end].find(|c: char| c.is_ascii_whitespace() || c == '/').map_or(end, |p| lt + 1 + p);
            let empty = b[end - 1] == b'/';
            els.push(El { name: (lt + 1, name_end), parent: open.last().copied().unwrap_or(NONE), open: (lt, i), close: (i, i), after: els.len() + 1 });
            if !empty {
                open.push(els.len() - 1);
            }
        }
        open.is_empty().then_some(Xml { src, els })
    }

    pub fn name(&self, e: usize) -> &'a str {
        &self.src[self.els[e].name.0..self.els[e].name.1]
    }

    /// The name without its prefix.
    pub fn local(&self, e: usize) -> &'a str {
        let n = self.name(e);
        n.rsplit_once(':').map_or(n, |x| x.1)
    }

    pub fn tag(&self, e: usize) -> &'a str {
        &self.src[self.els[e].open.0..self.els[e].open.1]
    }

    pub fn is_empty(&self, e: usize) -> bool {
        self.els[e].close.0 == self.els[e].close.1
    }

    /// The whole element.
    pub fn range(&self, e: usize) -> (usize, usize) {
        (self.els[e].open.0, self.els[e].close.1)
    }

    pub fn text(&self, r: (usize, usize)) -> &'a str {
        &self.src[r.0..r.1]
    }

    pub fn whole(&self, e: usize) -> &'a str {
        self.text(self.range(e))
    }

    /// What is between the tags.
    pub fn inner(&self, e: usize) -> (usize, usize) {
        (self.els[e].open.1, self.els[e].close.0)
    }

    pub fn attr(&self, e: usize, name: &str) -> Option<Cow<'a, str>> {
        attrs(self.tag(e)).find(|(k, _, _)| *k == name).map(|(_, v, _)| unescape(v))
    }

    pub fn children(&self, e: usize) -> impl Iterator<Item = usize> + '_ {
        let end = self.els[e].after;
        let mut c = e + 1;
        std::iter::from_fn(move || {
            let now = c;
            (now < end).then(|| {
                c = self.els[now].after;
                now
            })
        })
    }

    pub fn child(&self, e: usize, name: &str) -> Option<usize> {
        self.children(e).find(|c| self.name(*c) == name)
    }

    /// The elements inside `e`, in order.
    pub fn inside(&self, e: usize) -> std::ops::Range<usize> {
        e + 1..self.els[e].after
    }

    pub fn named<'s>(&'s self, name: &'s str) -> impl Iterator<Item = usize> + 's {
        (0..self.els.len()).filter(move |e| self.name(*e) == name)
    }

    /// The nearest element above `e` with this name.
    pub fn above(&self, e: usize, name: &str) -> Option<usize> {
        let mut p = self.els[e].parent;
        while p != NONE {
            if self.name(p) == name {
                return Some(p);
            }
            p = self.els[p].parent;
        }
        None
    }

    /// The elements open at byte `at`, outermost first, from below `top`.
    pub fn open_at(&self, at: usize, top: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut e = top;
        'down: loop {
            for c in self.children(e) {
                let (from, to) = self.inner(c);
                if from <= at && at <= to && !self.is_empty(c) {
                    out.push(c);
                    e = c;
                    continue 'down;
                }
                if self.els[c].open.0 > at {
                    break;
                }
            }
            return out;
        }
    }
}

impl El {
    fn name_in<'a>(&self, src: &'a str) -> &'a str {
        &src[self.name.0..self.name.1]
    }
}

/// The attributes of a start tag: name, raw value, the range of ` name="value"`.
pub fn attrs(tag: &str) -> impl Iterator<Item = (&str, &str, (usize, usize))> {
    let mut at = tag.find(|c: char| c.is_ascii_whitespace()).unwrap_or(tag.len());
    std::iter::from_fn(move || {
        let from = at;
        let start = at + tag.get(at..)?.find(|c: char| !c.is_ascii_whitespace())?;
        let eq = start + tag[start..].find('=')?;
        let q = eq + 1 + tag[eq + 1..].find(['"', '\''])?;
        let end = q + 1 + tag[q + 1..].find(tag.as_bytes()[q] as char)?;
        at = end + 1;
        Some((tag[start..eq].trim(), &tag[q + 1..end], (from, at)))
    })
}

/// A start tag with an attribute set (`value` unescaped), or without it.
pub fn set_attr(tag: &str, name: &str, value: Option<&str>) -> String {
    let new = value.map(|v| format!(" {name}=\"{}\"", escape_attr(v))).unwrap_or_default();
    if let Some((_, _, (a, b))) = attrs(tag).find(|(k, _, _)| *k == name) {
        return format!("{}{new}{}", &tag[..a], &tag[b..]);
    }
    let at = tag.trim_end_matches('>').trim_end_matches('/').trim_end().len();
    format!("{}{new}{}", &tag[..at], &tag[at..])
}

/// For an attribute, whose line breaks a reader would take for spaces.
pub fn escape_attr(s: &str) -> Cow<'_, str> {
    if !s.contains(['\n', '\t', '\r']) {
        return escape(s);
    }
    Cow::Owned(escape(s).replace('\n', "&#10;").replace('\t', "&#9;").replace('\r', "&#13;"))
}

pub fn escape(s: &str) -> Cow<'_, str> {
    if !s.contains(['&', '<', '>', '"']) {
        return Cow::Borrowed(s);
    }
    let mut o = String::with_capacity(s.len() + 16);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c => o.push(c),
        }
    }
    Cow::Owned(o)
}

pub fn unescape(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    Cow::Owned(chars(s).map(|(c, _, _)| c).collect())
}

/// The characters of raw text, entities read, with the bytes each takes.
pub fn chars(s: &str) -> impl Iterator<Item = (char, usize, usize)> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        let rest = s.get(at..)?;
        let c = rest.chars().next()?;
        let from = at;
        if c == '&' {
            if let Some(end) = rest.find(';').filter(|e| *e <= 10) {
                let name = &rest[1..end];
                let known = match name {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => name.strip_prefix('#').and_then(|n| n.strip_prefix(['x', 'X']).map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok())).and_then(char::from_u32),
                };
                if let Some(k) = known {
                    at += end + 1;
                    return Some((k, from, at));
                }
            }
        }
        at += c.len_utf8();
        Some((c, from, at))
    })
}

/// Replacements of byte ranges, applied together. Ranges do not overlap; what goes in
/// at one place goes in the order it was added.
#[derive(Clone, Default, Debug)]
pub struct Edits(Vec<(usize, usize, String)>);

impl Edits {
    pub fn put(&mut self, from: usize, to: usize, text: impl Into<String>) {
        self.0.push((from, to, text.into()));
    }

    pub fn insert(&mut self, at: usize, text: impl Into<String>) {
        self.put(at, at, text);
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Without the edits inside a stretch that another one replaces or takes out: what
    /// they changed is not there any more.
    pub fn outermost(mut self) -> Edits {
        let all = std::mem::take(&mut self.0);
        let mut big: Vec<(usize, usize)> = all.iter().filter(|e| e.0 < e.1).map(|e| (e.0, e.1)).collect();
        big.sort_unstable_by_key(|r| (r.0, std::cmp::Reverse(r.1)));
        let mut end = 0;
        big.retain(|r| {
            let out = r.1 > end;
            end = end.max(r.1);
            out
        });
        self.0 = all
            .into_iter()
            .filter(|e| {
                let k = big.partition_point(|r| r.0 <= e.0);
                !k.checked_sub(1).map(|k| big[k]).is_some_and(|r| (r.0, r.1) != (e.0, e.1) && if e.0 == e.1 { r.0 < e.0 && e.0 < r.1 } else { e.1 <= r.1 })
            })
            .collect();
        self
    }

    /// Whether any of the new text holds `s`.
    pub fn contains(&self, s: &str) -> bool {
        self.0.iter().any(|e| e.2.contains(s))
    }

    pub fn append(&mut self, other: Edits) {
        self.0.extend(other.0);
    }

    /// The edits that lie within a range.
    pub fn within(&self, from: usize, to: usize) -> Edits {
        Edits(self.0.iter().filter(|(a, b, _)| *a >= from && *b <= to).cloned().collect())
    }

    /// The text with the edits, or `None` when two of them touch the same bytes.
    pub fn apply(self, src: &str) -> Option<String> {
        self.apply_in(src, 0, src.len())
    }

    /// Only bytes `from` to `to` of the text, with the edits in there.
    pub fn apply_in(mut self, src: &str, from: usize, to: usize) -> Option<String> {
        // Insertions go before a replacement that starts at the same byte.
        self.0.sort_by_key(|(a, b, _)| (*a, *b != *a));
        let mut out = String::with_capacity(to - from + self.0.iter().map(|e| e.2.len()).sum::<usize>());
        let mut at = from;
        for (a, b, t) in &self.0 {
            out.push_str(src.get(at..*a)?);
            out.push_str(t);
            at = *b;
        }
        out.push_str(src.get(at..to)?);
        Some(out)
    }
}

/// An OpenDocument part with the prefixes it uses declared.
pub fn declare(xml: &str) -> Option<String> {
    const NAMES: [(&str, &str); 19] = [
        ("office", "urn:oasis:names:tc:opendocument:xmlns:office:1.0"),
        ("text", "urn:oasis:names:tc:opendocument:xmlns:text:1.0"),
        ("style", "urn:oasis:names:tc:opendocument:xmlns:style:1.0"),
        ("table", "urn:oasis:names:tc:opendocument:xmlns:table:1.0"),
        ("draw", "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"),
        ("fo", "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"),
        ("svg", "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"),
        ("number", "urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0"),
        ("presentation", "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0"),
        ("of", "urn:oasis:names:tc:opendocument:xmlns:of:1.2"),
        ("xlink", "http://www.w3.org/1999/xlink"),
        ("dc", "http://purl.org/dc/elements/1.1/"),
        ("meta", "urn:oasis:names:tc:opendocument:xmlns:meta:1.0"),
        ("chart", "urn:oasis:names:tc:opendocument:xmlns:chart:1.0"),
        ("anim", "urn:oasis:names:tc:opendocument:xmlns:animation:1.0"),
        ("smil", "urn:oasis:names:tc:opendocument:xmlns:smil-compatible:1.0"),
        ("script", "urn:oasis:names:tc:opendocument:xmlns:script:1.0"),
        ("dom", "http://www.w3.org/2001/xml-events"),
        ("loext", "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0"),
    ];
    let x = Xml::parse(xml).filter(|x| !x.els.is_empty())?;
    let mut tag = x.tag(0).to_string();
    for (p, uri) in NAMES {
        let key = format!("xmlns:{p}");
        if x.attr(0, &key).is_none() && (xml.contains(&format!("<{p}:")) || xml.contains(&format!(" {p}:")) || xml.contains(&format!("\"{p}:=")) || p == "dom" && xml.contains("\"dom:")) {
            tag = set_attr(&tag, &key, Some(uri));
        }
    }
    if tag == x.tag(0) {
        return Some(xml.to_string());
    }
    let (a, b) = x.els[0].open;
    Some(format!("{}{tag}{}", &xml[..a], &xml[b..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const X: &str = "<?xml version='1.0'?><!-- <x> --><a n=\"1 &amp; 2\"><b/>one<c k='>'><d>t&#x41;</d></c><![CDATA[<z>]]></a>";

    #[test]
    fn positions() {
        let x = Xml::parse(X).unwrap();
        assert_eq!((0..x.els.len()).map(|e| x.name(e)).collect::<Vec<_>>(), ["a", "b", "c", "d"]);
        assert_eq!(x.attr(0, "n").unwrap(), "1 & 2");
        assert_eq!(x.children(0).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(x.text(x.inner(3)), "t&#x41;");
        assert_eq!(unescape("t&#x41;&bad;"), "tA&bad;");
        assert_eq!(x.open_at(x.inner(3).0 + 1, 0), [2, 3]);
        assert!(Xml::parse("<a><b></a></b>").is_none() && Xml::parse("<a>").is_none());
    }

    #[test]
    fn edits_leave_the_rest() {
        let mut e = Edits::default();
        e.put(3, 4, "X");
        e.insert(3, "<");
        e.insert(0, ">");
        assert_eq!(e.apply("abcdef").unwrap(), ">abc<Xef");
        let mut e = Edits::default();
        e.put(0, 3, "");
        e.put(2, 4, "");
        assert!(e.apply("abcdef").is_none());
        assert_eq!(set_attr("<a b=\"1\"/>", "c", Some("<")), "<a b=\"1\" c=\"&lt;\"/>");
        assert_eq!(set_attr("<a b=\"1\" c='2'>", "b", None), "<a c='2'>");
    }
}
