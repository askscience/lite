//! The HTML toolkit of lite-feeds' core (`apps/feeds/core/src/html.rs`), copied
//! for mail bodies: the tokenizer, entities and plain-text conversion the
//! reader's rich text and the compose's markup are built from.
//!
//! Feeds: a small, lenient HTML toolkit: a tokenizer, entity decoding, a tolerant
//! tree builder, plain-text conversion and the feed-content sanitizer.
//!
//! Feed content is untrusted HTML from the network. It reaches the window
//! only through [`sanitize`], which rebuilds it from an allow-list of tags
//! and attributes: no scripts, styles, frames, forms, event handlers or
//! `javascript:` URLs survive, and the output is always balanced.

use std::collections::HashMap;

/* ── Entities ───────────────────────────────────────────────── */

/// Named entities beyond the XML five that feeds commonly use.
const NAMED: &[(&str, u32)] = &[
    ("nbsp", 160), ("iexcl", 161), ("cent", 162), ("pound", 163), ("curren", 164), ("yen", 165),
    ("brvbar", 166), ("sect", 167), ("uml", 168), ("copy", 169), ("ordf", 170), ("laquo", 171),
    ("not", 172), ("shy", 173), ("reg", 174), ("macr", 175), ("deg", 176), ("plusmn", 177),
    ("sup2", 178), ("sup3", 179), ("acute", 180), ("micro", 181), ("para", 182), ("middot", 183),
    ("cedil", 184), ("sup1", 185), ("ordm", 186), ("raquo", 187), ("frac14", 188), ("frac12", 189),
    ("frac34", 190), ("iquest", 191), ("Agrave", 192), ("Aacute", 193), ("Acirc", 194),
    ("Atilde", 195), ("Auml", 196), ("Aring", 197), ("AElig", 198), ("Ccedil", 199), ("Egrave", 200),
    ("Eacute", 201), ("Ecirc", 202), ("Euml", 203), ("Igrave", 204), ("Iacute", 205), ("Icirc", 206),
    ("Iuml", 207), ("ETH", 208), ("Ntilde", 209), ("Ograve", 210), ("Oacute", 211), ("Ocirc", 212),
    ("Otilde", 213), ("Ouml", 214), ("times", 215), ("Oslash", 216), ("Ugrave", 217), ("Uacute", 218),
    ("Ucirc", 219), ("Uuml", 220), ("Yacute", 221), ("THORN", 222), ("szlig", 223), ("agrave", 224),
    ("aacute", 225), ("acirc", 226), ("atilde", 227), ("auml", 228), ("aring", 229), ("aelig", 230),
    ("ccedil", 231), ("egrave", 232), ("eacute", 233), ("ecirc", 234), ("euml", 235), ("igrave", 236),
    ("iacute", 237), ("icirc", 238), ("iuml", 239), ("eth", 240), ("ntilde", 241), ("ograve", 242),
    ("oacute", 243), ("ocirc", 244), ("otilde", 245), ("ouml", 246), ("divide", 247), ("oslash", 248),
    ("ugrave", 249), ("uacute", 250), ("ucirc", 251), ("uuml", 252), ("yacute", 253), ("thorn", 254),
    ("yuml", 255), ("OElig", 338), ("oelig", 339), ("Scaron", 352), ("scaron", 353), ("Yuml", 376),
    ("fnof", 402), ("circ", 710), ("tilde", 732), ("ensp", 8194), ("emsp", 8195), ("thinsp", 8201),
    ("zwnj", 8204), ("zwj", 8205), ("lrm", 8206), ("rlm", 8207), ("ndash", 8211), ("mdash", 8212),
    ("lsquo", 8216), ("rsquo", 8217), ("sbquo", 8218), ("ldquo", 8220), ("rdquo", 8221),
    ("bdquo", 8222), ("dagger", 8224), ("Dagger", 8225), ("bull", 8226), ("hellip", 8230),
    ("permil", 8240), ("prime", 8242), ("Prime", 8243), ("lsaquo", 8249), ("rsaquo", 8250),
    ("euro", 8364), ("trade", 8482), ("larr", 8592), ("uarr", 8593), ("rarr", 8594), ("darr", 8595),
    ("harr", 8596), ("minus", 8722), ("le", 8804), ("ge", 8805), ("ne", 8800), ("infin", 8734),
    ("hearts", 9829), ("check", 10003), ("apos", 39), ("quot", 34), ("amp", 38), ("lt", 60), ("gt", 62),
];

fn named_entity(name: &str) -> Option<u32> {
    NAMED.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

/// Decode HTML character references (`&amp;`, `&#233;`, `&#xE9;`, `&eacute;`).
/// Unknown or malformed references are kept as written.
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let end = rest[1..].find(|c: char| c == ';' || c == '&' || c.is_whitespace() || c == '<').map(|i| i + 1);
        match end {
            Some(e) if e <= 33 && rest.as_bytes().get(e) == Some(&b';') => {
                let name = &rest[1..e];
                let code = if let Some(num) = name.strip_prefix('#') {
                    if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        num.parse::<u32>().ok()
                    }
                } else {
                    named_entity(name)
                };
                match code.and_then(char::from_u32) {
                    Some(c) => {
                        out.push(c);
                        rest = &rest[e + 1..];
                    }
                    None => {
                        out.push('&');
                        rest = &rest[1..];
                    }
                }
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Escape text for HTML element content and attribute values.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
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

/// Make XML from the wild parseable: HTML-only named entities become numeric
/// references and stray `&` become `&amp;`. CDATA sections are left alone.
pub fn fix_xml_entities(xml: &str) -> String {
    if !xml.contains('&') {
        return xml.to_string();
    }
    let mut out = String::with_capacity(xml.len() + 64);
    let mut rest = xml;
    loop {
        let amp = rest.find('&');
        let cdata = rest.find("<![CDATA[");
        match (amp, cdata) {
            (None, _) => {
                out.push_str(rest);
                break;
            }
            (Some(a), Some(c)) if c < a => {
                let end = rest[c..].find("]]>").map(|e| c + e + 3).unwrap_or(rest.len());
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            }
            (Some(a), _) => {
                out.push_str(&rest[..a]);
                rest = &rest[a..];
                let semi = rest[1..].find(';').map(|i| i + 1).filter(|&i| i <= 33);
                let name = semi.map(|i| &rest[1..i]);
                match name {
                    Some("amp" | "lt" | "gt" | "quot" | "apos") => {
                        out.push('&');
                        rest = &rest[1..];
                    }
                    Some(n) if n.starts_with('#') && n.len() > 1 && n[1..].trim_start_matches(['x', 'X']).chars().all(|c| c.is_ascii_hexdigit()) => {
                        out.push('&');
                        rest = &rest[1..];
                    }
                    Some(n) if named_entity(n).is_some() => {
                        out.push_str(&format!("&#{};", named_entity(n).unwrap_or(63)));
                        rest = &rest[n.len() + 2..];
                    }
                    _ => {
                        out.push_str("&amp;");
                        rest = &rest[1..];
                    }
                }
            }
        }
    }
    out
}

/* ── Tokenizer ──────────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Start { name: String, attrs: Vec<(String, String)>, self_closing: bool },
    End { name: String },
    /// Text with entities already decoded.
    Text(String),
}

pub const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr", "param",
];

/// Elements whose content is raw text up to their end tag.
const RAW: &[&str] = &["script", "style", "textarea", "title", "xmp", "noembed", "noframes", "iframe", "noscript", "svg", "math"];

pub fn is_void(name: &str) -> bool {
    VOID.contains(&name)
}

/// Split HTML into tokens. Never fails: malformed markup becomes text.
pub fn tokenize(html: &str) -> Vec<Token> {
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut text_start = 0;
    let flush = |out: &mut Vec<Token>, from: usize, to: usize| {
        if to > from {
            out.push(Token::Text(decode_entities(&html[from..to])));
        }
    };
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &html[i..];
        if let Some(after) = rest.strip_prefix("<!--") {
            flush(&mut out, text_start, i);
            let end = after.find("-->").map(|e| i + 4 + e + 3).unwrap_or(bytes.len());
            i = end;
            text_start = i;
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            flush(&mut out, text_start, i);
            let end = rest.find("]]>").map(|e| i + e).unwrap_or(bytes.len());
            out.push(Token::Text(html[i + 9..end.max(i + 9)].to_string()));
            i = (end + 3).min(bytes.len());
            text_start = i;
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            flush(&mut out, text_start, i);
            let end = rest.find('>').map(|e| i + e + 1).unwrap_or(bytes.len());
            i = end;
            text_start = i;
            continue;
        }
        let closing = rest.starts_with("</");
        let name_from = if closing { i + 2 } else { i + 1 };
        let first = bytes.get(name_from).copied().unwrap_or(b' ');
        if !first.is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        flush(&mut out, text_start, i);
        let mut j = name_from;
        while j < bytes.len() && !bytes[j].is_ascii_whitespace() && bytes[j] != b'>' && bytes[j] != b'/' {
            j += 1;
        }
        let name = html[name_from..j].to_ascii_lowercase();
        // Attributes.
        let mut attrs = Vec::new();
        let mut self_closing = false;
        loop {
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= bytes.len() {
                break;
            }
            if bytes[j] == b'>' {
                j += 1;
                break;
            }
            if bytes[j] == b'/' {
                self_closing = true;
                j += 1;
                continue;
            }
            let an_from = j;
            while j < bytes.len() && !bytes[j].is_ascii_whitespace() && !matches!(bytes[j], b'=' | b'>' | b'/') {
                j += 1;
            }
            if j == an_from {
                j += 1;
                continue;
            }
            let an = html[an_from..j].to_ascii_lowercase();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let mut value = String::new();
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let q = bytes[j];
                    let v_from = j + 1;
                    let v_end = html[v_from..].find(q as char).map(|e| v_from + e).unwrap_or(bytes.len());
                    value = decode_entities(&html[v_from..v_end]);
                    j = (v_end + 1).min(bytes.len());
                } else {
                    let v_from = j;
                    while j < bytes.len() && !bytes[j].is_ascii_whitespace() && bytes[j] != b'>' {
                        j += 1;
                    }
                    value = decode_entities(&html[v_from..j]);
                }
            }
            if !closing && !attrs.iter().any(|(k, _): &(String, String)| *k == an) {
                attrs.push((an, value));
            }
        }
        i = j;
        text_start = i;
        if closing {
            out.push(Token::End { name });
            continue;
        }
        let raw = RAW.contains(&name.as_str()) && !self_closing;
        out.push(Token::Start { name: name.clone(), attrs, self_closing });
        if raw {
            // Skip to the matching end tag; the raw content is kept as text
            // (title/textarea need it; the others are dropped by consumers).
            let close = format!("</{name}");
            let lower = html[i..].to_ascii_lowercase();
            let end = lower.find(&close).map(|e| i + e).unwrap_or(bytes.len());
            if end > i {
                let inner = &html[i..end];
                let text = if matches!(name.as_str(), "title" | "textarea") { decode_entities(inner) } else { inner.to_string() };
                out.push(Token::Text(text));
            }
            out.push(Token::End { name: name.clone() });
            i = html[end..].find('>').map(|e| end + e + 1).unwrap_or(bytes.len());
            text_start = i;
        }
    }
    flush(&mut out, text_start, bytes.len());
    out
}

pub fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/* ── URLs ───────────────────────────────────────────────────── */

/// Resolve `href` against `base`; only http(s) results are returned.
pub fn absolute_url(href: &str, base: Option<&url::Url>) -> Option<String> {
    let href = href.trim();
    if href.is_empty() {
        return None;
    }
    let parsed = match url::Url::parse(href) {
        Ok(u) => u,
        Err(url::ParseError::RelativeUrlWithoutBase) => base?.join(href).ok()?,
        Err(_) => return None,
    };
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.to_string())
}

/* ── Plain text ─────────────────────────────────────────────── */

const BLOCK: &[&str] = &[
    "p", "div", "br", "li", "ul", "ol", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "pre", "tr", "table",
    "section", "article", "header", "footer", "figure", "figcaption", "hr", "dd", "dt", "dl", "main", "aside",
];
const DROP_CONTENT: &[&str] = &["script", "style", "noscript", "iframe", "svg", "math", "template", "head", "title", "textarea", "select", "button", "form", "object"];

/// Readable plain text from HTML: blocks become line breaks, list items get a
/// dash, scripts/styles vanish, whitespace is collapsed.
pub fn to_text(html: &str) -> String {
    let mut out = String::new();
    let mut skip = 0usize;
    let mut skip_name = String::new();
    for tok in tokenize(html) {
        match tok {
            Token::Start { name, self_closing, .. } => {
                if skip > 0 {
                    if name == skip_name && !self_closing {
                        skip += 1;
                    }
                    continue;
                }
                if DROP_CONTENT.contains(&name.as_str()) && !self_closing {
                    skip = 1;
                    skip_name = name;
                    continue;
                }
                if BLOCK.contains(&name.as_str()) {
                    out.push('\n');
                }
                if name == "li" {
                    out.push_str("- ");
                }
            }
            Token::End { name } => {
                if skip > 0 {
                    if name == skip_name {
                        skip -= 1;
                    }
                    continue;
                }
                if BLOCK.contains(&name.as_str()) && name != "li" {
                    out.push('\n');
                }
            }
            Token::Text(t) => {
                if skip == 0 {
                    out.push_str(&t);
                }
            }
        }
    }
    collapse(&out)
}

/// Collapse runs of spaces inside lines and runs of blank lines.
pub fn collapse(s: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut blank = false;
    for line in s.lines() {
        let l: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() || l == "-" {
            if !lines.is_empty() {
                blank = true;
            }
            continue;
        }
        if blank {
            lines.push(String::new());
            blank = false;
        }
        lines.push(l);
    }
    lines.join("\n").trim().to_string()
}

/// One line of text from inline HTML (titles): tags stripped, entities
/// decoded (twice, for the many feeds that double-escape titles).
pub fn inline_text(s: &str) -> String {
    let once = if s.contains('<') { to_text(s) } else { decode_entities(s) };
    let twice = if once.contains('&') { decode_entities(&once) } else { once };
    twice.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Cut at a character boundary, adding an ellipsis.
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max).collect();
    if let Some(sp) = t.rfind(char::is_whitespace) {
        if sp > max * 3 / 4 {
            t.truncate(sp);
        }
    }
    t.push('…');
    t
}

/* ── Sanitizer ──────────────────────────────────────────────── */

const ALLOWED: &[&str] = &[
    "a", "abbr", "b", "blockquote", "br", "caption", "cite", "code", "dd", "del", "details", "dfn", "div", "dl",
    "dt", "em", "figcaption", "figure", "h1", "h2", "h3", "h4", "h5", "h6", "hr", "i", "img", "ins", "kbd", "li",
    "mark", "ol", "p", "pre", "q", "s", "samp", "small", "span", "strong", "sub", "summary", "sup", "table",
    "tbody", "td", "tfoot", "th", "thead", "time", "tr", "u", "ul", "audio", "video", "source",
];

/// Options for [`sanitize`].
#[derive(Default, Clone)]
pub struct SanitizeOptions<'a> {
    /// Base URL relative links and images resolve against.
    pub base: Option<&'a str>,
    /// When set, image URLs are rewritten to `<proxy><percent-encoded url>`.
    pub image_proxy: Option<&'a str>,
}

pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3 / 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The first usable image URL of an `<img>`: `src`, or the lazy-loading
/// attributes sites use when `src` is a placeholder.
fn image_src(attrs: &[(String, String)]) -> Option<String> {
    let src = attr(attrs, "src").unwrap_or("");
    let placeholder = src.is_empty() || src.starts_with("data:") || src.contains("placeholder") || src.contains("blank.gif");
    if placeholder {
        for k in ["data-src", "data-lazy-src", "data-original", "data-url"] {
            if let Some(v) = attr(attrs, k).filter(|v| !v.trim().is_empty()) {
                return Some(v.to_string());
            }
        }
        if let Some(set) = attr(attrs, "srcset").or_else(|| attr(attrs, "data-srcset")) {
            if let Some(first) = set.split(',').next().and_then(|c| c.split_whitespace().next()) {
                return Some(first.to_string());
            }
        }
        if src.starts_with("data:") || src.is_empty() {
            return None;
        }
    }
    Some(src.to_string())
}

/// Rebuild untrusted HTML from the allow-list. The result is balanced and
/// safe to insert with `innerHTML`.
pub fn sanitize(html: &str, opts: &SanitizeOptions<'_>) -> String {
    let base = opts.base.and_then(|b| url::Url::parse(b).ok());
    let mut out = String::with_capacity(html.len());
    let mut stack: Vec<String> = Vec::new();
    let mut skip = 0usize;
    let mut skip_name = String::new();
    for tok in tokenize(html) {
        match tok {
            Token::Start { name, attrs, self_closing } => {
                if skip > 0 {
                    if name == skip_name && !self_closing {
                        skip += 1;
                    }
                    continue;
                }
                if name == "iframe" {
                    // An embedded player becomes a link to it.
                    if let Some(src) = attr(&attrs, "src").and_then(|s| absolute_url(s, base.as_ref())) {
                        out.push_str(&format!(
                            "<p><a href=\"{0}\" target=\"_blank\" rel=\"noopener noreferrer\">{0}</a></p>",
                            escape(&src)
                        ));
                    }
                    if !self_closing {
                        skip = 1;
                        skip_name = name;
                    }
                    continue;
                }
                if DROP_CONTENT.contains(&name.as_str()) {
                    if !self_closing && !is_void(&name) {
                        skip = 1;
                        skip_name = name;
                    }
                    continue;
                }
                if !ALLOWED.contains(&name.as_str()) {
                    continue;
                }
                let mut tag = String::new();
                // Article headings sit below the article's own title.
                let out_name = match name.as_str() {
                    "h1" => "h2",
                    other => other,
                };
                tag.push('<');
                tag.push_str(out_name);
                match name.as_str() {
                    "a" => {
                        let href = attr(&attrs, "href").unwrap_or("").trim();
                        let safe = if href.starts_with("mailto:") {
                            Some(href.to_string())
                        } else if href.starts_with('#') {
                            None
                        } else {
                            absolute_url(href, base.as_ref())
                        };
                        if let Some(h) = safe {
                            tag.push_str(&format!(" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\"", escape(&h)));
                        }
                        if let Some(t) = attr(&attrs, "title") {
                            tag.push_str(&format!(" title=\"{}\"", escape(t)));
                        }
                    }
                    "img" => {
                        let Some(src) = image_src(&attrs).and_then(|s| absolute_url(&s, base.as_ref())) else { continue };
                        let shown = match opts.image_proxy {
                            Some(p) => format!("{p}{}", percent_encode(&src)),
                            None => src,
                        };
                        tag.push_str(&format!(" src=\"{}\" loading=\"lazy\" decoding=\"async\" referrerpolicy=\"no-referrer\"", escape(&shown)));
                        for k in ["alt", "title"] {
                            if let Some(v) = attr(&attrs, k) {
                                tag.push_str(&format!(" {k}=\"{}\"", escape(v)));
                            }
                        }
                        for k in ["width", "height"] {
                            if let Some(v) = attr(&attrs, k).filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit())) {
                                tag.push_str(&format!(" {k}=\"{v}\""));
                            }
                        }
                    }
                    "audio" | "video" | "source" => {
                        if let Some(src) = attr(&attrs, "src").and_then(|s| absolute_url(s, base.as_ref())) {
                            tag.push_str(&format!(" src=\"{}\"", escape(&src)));
                        }
                        if name == "source" {
                            if let Some(t) = attr(&attrs, "type") {
                                tag.push_str(&format!(" type=\"{}\"", escape(t)));
                            }
                        } else {
                            tag.push_str(" controls preload=\"none\"");
                            if let Some(p) = attr(&attrs, "poster").and_then(|s| absolute_url(s, base.as_ref())) {
                                let shown = match opts.image_proxy {
                                    Some(px) => format!("{px}{}", percent_encode(&p)),
                                    None => p,
                                };
                                tag.push_str(&format!(" poster=\"{}\"", escape(&shown)));
                            }
                        }
                    }
                    "td" | "th" => {
                        for k in ["colspan", "rowspan"] {
                            if let Some(v) = attr(&attrs, k).filter(|v| !v.is_empty() && v.len() < 4 && v.chars().all(|c| c.is_ascii_digit())) {
                                tag.push_str(&format!(" {k}=\"{v}\""));
                            }
                        }
                    }
                    "ol" => {
                        if let Some(v) = attr(&attrs, "start").filter(|v| !v.is_empty() && v.len() < 7 && v.chars().all(|c| c.is_ascii_digit())) {
                            tag.push_str(&format!(" start=\"{v}\""));
                        }
                    }
                    "time" => {
                        if let Some(v) = attr(&attrs, "datetime") {
                            tag.push_str(&format!(" datetime=\"{}\"", escape(v)));
                        }
                    }
                    "abbr" => {
                        if let Some(v) = attr(&attrs, "title") {
                            tag.push_str(&format!(" title=\"{}\"", escape(v)));
                        }
                    }
                    _ => {}
                }
                tag.push('>');
                out.push_str(&tag);
                if !is_void(&name) && !self_closing {
                    stack.push(out_name.to_string());
                } else if !is_void(&name) {
                    out.push_str(&format!("</{out_name}>"));
                }
            }
            Token::End { name } => {
                if skip > 0 {
                    if name == skip_name {
                        skip -= 1;
                    }
                    continue;
                }
                let out_name = if name == "h1" { "h2".to_string() } else { name };
                if let Some(pos) = stack.iter().rposition(|n| *n == out_name) {
                    while stack.len() > pos {
                        let n = stack.pop().unwrap_or_default();
                        out.push_str(&format!("</{n}>"));
                    }
                }
            }
            Token::Text(t) => {
                if skip == 0 {
                    out.push_str(&escape(&t));
                }
            }
        }
    }
    while let Some(n) = stack.pop() {
        out.push_str(&format!("</{n}>"));
    }
    out
}

/// The first image URL in an HTML fragment (a list thumbnail).
pub fn first_image(html: &str, base: Option<&str>) -> Option<String> {
    let base = base.and_then(|b| url::Url::parse(b).ok());
    for tok in tokenize(html) {
        if let Token::Start { name, attrs, .. } = tok {
            if name == "img" {
                // Tracking pixels are 1x1.
                let tiny = ["width", "height"].iter().any(|k| matches!(attr(&attrs, k), Some("1") | Some("0")));
                if tiny {
                    continue;
                }
                if let Some(u) = image_src(&attrs).and_then(|s| absolute_url(&s, base.as_ref())) {
                    return Some(u);
                }
            }
        }
    }
    None
}

/* ── Tree (for extraction) ──────────────────────────────────── */

#[derive(Debug, Clone)]
pub enum Node {
    Element { name: String, attrs: Vec<(String, String)>, children: Vec<usize> },
    Text(String),
}

/// A tolerant DOM: index 0 is the root.
#[derive(Debug, Default)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub parent: Vec<usize>,
}

/// Tags whose start implicitly closes an open `<p>`.
const CLOSES_P: &[&str] = &[
    "p", "div", "ul", "ol", "table", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "pre", "section", "article",
    "header", "footer", "figure", "hr", "dl", "aside", "nav", "form", "main",
];

impl Tree {
    pub fn parse(html: &str) -> Tree {
        let mut t = Tree {
            nodes: vec![Node::Element { name: "#root".into(), attrs: vec![], children: vec![] }],
            parent: vec![0],
        };
        let mut stack: Vec<usize> = vec![0];
        for tok in tokenize(html) {
            match tok {
                Token::Start { name, attrs, self_closing } => {
                    if CLOSES_P.contains(&name.as_str()) || name == "li" {
                        let target = if name == "li" { "li" } else { "p" };
                        if let Some(pos) = stack.iter().rposition(|&i| t.name(i) == target) {
                            // Only close within the nearest list/block scope.
                            let blocked = stack[pos + 1..].iter().any(|&i| matches!(t.name(i), "ul" | "ol" | "div" | "table"));
                            if !blocked {
                                stack.truncate(pos);
                            }
                        }
                    }
                    let cur = *stack.last().unwrap_or(&0);
                    let id = t.push(cur, Node::Element { name: name.clone(), attrs, children: vec![] });
                    if !is_void(&name) && !self_closing {
                        stack.push(id);
                    }
                }
                Token::End { name } => {
                    if let Some(pos) = stack.iter().rposition(|&i| t.name(i) == name) {
                        if pos > 0 {
                            stack.truncate(pos);
                        }
                    }
                }
                Token::Text(s) => {
                    let cur = *stack.last().unwrap_or(&0);
                    t.push(cur, Node::Text(s));
                }
            }
        }
        t
    }

    fn push(&mut self, parent: usize, node: Node) -> usize {
        let id = self.nodes.len();
        self.nodes.push(node);
        self.parent.push(parent);
        if let Node::Element { children, .. } = &mut self.nodes[parent] {
            children.push(id);
        }
        id
    }

    pub fn name(&self, id: usize) -> &str {
        match &self.nodes[id] {
            Node::Element { name, .. } => name,
            Node::Text(_) => "#text",
        }
    }

    pub fn attrs(&self, id: usize) -> &[(String, String)] {
        match &self.nodes[id] {
            Node::Element { attrs, .. } => attrs,
            Node::Text(_) => &[],
        }
    }

    pub fn children(&self, id: usize) -> &[usize] {
        match &self.nodes[id] {
            Node::Element { children, .. } => children,
            Node::Text(_) => &[],
        }
    }

    /// All text below `id`.
    pub fn text(&self, id: usize) -> String {
        let mut out = String::new();
        self.collect_text(id, &mut out);
        out
    }

    fn collect_text(&self, id: usize, out: &mut String) {
        match &self.nodes[id] {
            Node::Text(s) => out.push_str(s),
            Node::Element { name, children, .. } => {
                if DROP_CONTENT.contains(&name.as_str()) {
                    return;
                }
                for &c in children {
                    self.collect_text(c, out);
                }
                if BLOCK.contains(&name.as_str()) {
                    out.push(' ');
                }
            }
        }
    }

    /// Serialize the subtree at `id` back to HTML (raw; sanitize afterwards).
    pub fn html(&self, id: usize, skip: &dyn Fn(usize) -> bool) -> String {
        let mut out = String::new();
        self.write_html(id, &mut out, skip);
        out
    }

    fn write_html(&self, id: usize, out: &mut String, skip: &dyn Fn(usize) -> bool) {
        if skip(id) {
            return;
        }
        match &self.nodes[id] {
            Node::Text(s) => out.push_str(&escape(s)),
            Node::Element { name, attrs, children } => {
                let real = name != "#root";
                if real {
                    out.push('<');
                    out.push_str(name);
                    for (k, v) in attrs {
                        out.push_str(&format!(" {k}=\"{}\"", escape(v)));
                    }
                    out.push('>');
                }
                for &c in children {
                    self.write_html(c, out, skip);
                }
                if real && !is_void(name) {
                    out.push_str(&format!("</{name}>"));
                }
            }
        }
    }

    /// Descendant element ids (pre-order), `id` included.
    pub fn descendants(&self, id: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut todo = vec![id];
        while let Some(n) = todo.pop() {
            if matches!(self.nodes[n], Node::Element { .. }) {
                out.push(n);
                for &c in self.children(n).iter().rev() {
                    todo.push(c);
                }
            }
        }
        out
    }
}

/// `<meta property="og:..." content="...">`-style values from a page head.
pub fn meta_tags(html: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for tok in tokenize(html) {
        match tok {
            Token::Start { name, attrs, .. } if name == "meta" => {
                let key = attr(&attrs, "property").or_else(|| attr(&attrs, "name")).map(|k| k.to_ascii_lowercase());
                if let (Some(k), Some(v)) = (key, attr(&attrs, "content")) {
                    out.entry(k).or_insert_with(|| v.to_string());
                }
            }
            Token::End { name } if name == "head" => break,
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entities_decode() {
        assert_eq!(decode_entities("a &amp; b &eacute; &#233; &#xE9; &bogus; & x"), "a & b é é é &bogus; & x");
        assert_eq!(decode_entities("caf&egrave;&nbsp;bar"), "cafè\u{a0}bar");
    }

    #[test]
    fn xml_entities_are_fixed_outside_cdata() {
        let x = "<t>a &nbsp; b & c &amp; &#38;</t><d><![CDATA[x &nbsp; & y]]></d>";
        assert_eq!(fix_xml_entities(x), "<t>a &#160; b &amp; c &amp; &#38;</t><d><![CDATA[x &nbsp; & y]]></d>");
    }

    #[test]
    fn sanitizer_strips_dangerous_markup() {
        let dirty = r#"<p onclick="evil()">Hi <script>alert(1)</script><b>there</b>
            <a href="javascript:alert(1)">bad</a> <a href="/rel">ok</a>
            <img src="x.png" onerror="evil()" width="10"><iframe src="https://www.youtube.com/embed/x"></iframe>
            <style>p{}</style><div style="color:red">unclosed"#;
        let clean = sanitize(dirty, &SanitizeOptions { base: Some("https://ex.com/a/b"), image_proxy: None });
        assert!(!clean.contains("script"), "{clean}");
        assert!(!clean.contains("onclick") && !clean.contains("onerror") && !clean.contains("style"), "{clean}");
        assert!(!clean.contains("javascript:"), "{clean}");
        assert!(clean.contains(r#"href="https://ex.com/rel""#), "{clean}");
        assert!(clean.contains(r#"src="https://ex.com/a/x.png""#), "{clean}");
        assert!(clean.contains(r#"loading="lazy""#));
        assert!(clean.contains("https://www.youtube.com/embed/x</a>"));
        assert!(clean.ends_with("unclosed</div></p>"), "{clean}");
    }

    #[test]
    fn sanitizer_proxies_images_and_handles_lazy_src() {
        let clean = sanitize(
            r#"<img src="data:image/gif;base64,R0" data-src="https://cdn.ex/p.jpg" alt="a">"#,
            &SanitizeOptions { base: None, image_proxy: Some("/api/feeds/img?u=") },
        );
        assert!(clean.contains("/api/feeds/img?u=https%3A%2F%2Fcdn.ex%2Fp.jpg"), "{clean}");
    }

    #[test]
    fn text_conversion() {
        let t = to_text("<h1>Title</h1><p>One&nbsp;two</p><ul><li>a</li><li>b</li></ul><script>x</script>");
        assert_eq!(t, "Title\n\nOne two\n\n- a\n- b");
        assert_eq!(inline_text("Tom &amp;amp; Jerry <b>live</b>"), "Tom & Jerry live");
    }

    #[test]
    fn tree_closes_paragraphs() {
        let t = Tree::parse("<div><p>one<p>two</div><p>three");
        let root_children = t.children(0);
        assert_eq!(root_children.len(), 2);
        let div = root_children[0];
        assert_eq!(t.children(div).len(), 2);
    }
}
