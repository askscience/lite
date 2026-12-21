//! A small, tolerant HTML/XHTML tokenizer and the chapter sanitizer.
//!
//! EPUB chapters are XHTML, but real books carry everything from strict XML
//! to tag soup, so the sanitizer works on tokens rather than a parsed tree:
//! it keeps an allowlist of elements and attributes, drops scripts, styles,
//! forms and embedded objects with their content, unwraps unknown elements
//! and rewrites every reference (images, links, ids, classes) so the result
//! is safe to place inside the window with `innerHTML`.
//!
//! [`flat_text`] returns exactly the text a browser's `textContent` gives for
//! the sanitized HTML: locations, highlights and search hits are offsets in
//! that string, so the server and the window count the same characters.

use std::borrow::Cow;

/* ── Entities ─────────────────────────────────────────────── */

/// Named entities seen in books (XHTML 1.1 DTD entities used without a DTD).
const ENTITIES: &[(&str, u32)] = &[
    ("amp", 38), ("lt", 60), ("gt", 62), ("quot", 34), ("apos", 39), ("nbsp", 160),
    ("iexcl", 161), ("cent", 162), ("pound", 163), ("curren", 164), ("yen", 165),
    ("brvbar", 166), ("sect", 167), ("uml", 168), ("copy", 169), ("ordf", 170),
    ("laquo", 171), ("not", 172), ("shy", 173), ("reg", 174), ("macr", 175),
    ("deg", 176), ("plusmn", 177), ("sup2", 178), ("sup3", 179), ("acute", 180),
    ("micro", 181), ("para", 182), ("middot", 183), ("cedil", 184), ("sup1", 185),
    ("ordm", 186), ("raquo", 187), ("frac14", 188), ("frac12", 189), ("frac34", 190),
    ("iquest", 191), ("Agrave", 192), ("Aacute", 193), ("Acirc", 194), ("Atilde", 195),
    ("Auml", 196), ("Aring", 197), ("AElig", 198), ("Ccedil", 199), ("Egrave", 200),
    ("Eacute", 201), ("Ecirc", 202), ("Euml", 203), ("Igrave", 204), ("Iacute", 205),
    ("Icirc", 206), ("Iuml", 207), ("ETH", 208), ("Ntilde", 209), ("Ograve", 210),
    ("Oacute", 211), ("Ocirc", 212), ("Otilde", 213), ("Ouml", 214), ("times", 215),
    ("Oslash", 216), ("Ugrave", 217), ("Uacute", 218), ("Ucirc", 219), ("Uuml", 220),
    ("Yacute", 221), ("THORN", 222), ("szlig", 223), ("agrave", 224), ("aacute", 225),
    ("acirc", 226), ("atilde", 227), ("auml", 228), ("aring", 229), ("aelig", 230),
    ("ccedil", 231), ("egrave", 232), ("eacute", 233), ("ecirc", 234), ("euml", 235),
    ("igrave", 236), ("iacute", 237), ("icirc", 238), ("iuml", 239), ("eth", 240),
    ("ntilde", 241), ("ograve", 242), ("oacute", 243), ("ocirc", 244), ("otilde", 245),
    ("ouml", 246), ("divide", 247), ("oslash", 248), ("ugrave", 249), ("uacute", 250),
    ("ucirc", 251), ("uuml", 252), ("yacute", 253), ("thorn", 254), ("yuml", 255),
    ("OElig", 338), ("oelig", 339), ("Scaron", 352), ("scaron", 353), ("Yuml", 376),
    ("fnof", 402), ("circ", 710), ("tilde", 732), ("ensp", 8194), ("emsp", 8195),
    ("thinsp", 8201), ("zwnj", 8204), ("zwj", 8205), ("lrm", 8206), ("rlm", 8207),
    ("ndash", 8211), ("mdash", 8212), ("lsquo", 8216), ("rsquo", 8217), ("sbquo", 8218),
    ("ldquo", 8220), ("rdquo", 8221), ("bdquo", 8222), ("dagger", 8224), ("Dagger", 8225),
    ("bull", 8226), ("hellip", 8230), ("permil", 8240), ("prime", 8242), ("Prime", 8243),
    ("lsaquo", 8249), ("rsaquo", 8250), ("oline", 8254), ("frasl", 8260), ("euro", 8364),
    ("trade", 8482), ("larr", 8592), ("uarr", 8593), ("rarr", 8594), ("darr", 8595),
    ("harr", 8596), ("minus", 8722), ("infin", 8734), ("ne", 8800), ("le", 8804),
    ("ge", 8805), ("alpha", 945), ("beta", 946), ("gamma", 947), ("delta", 948),
    ("pi", 960), ("sigma", 963), ("omega", 969), ("loz", 9674), ("hearts", 9829),
];

fn entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        return char::from_u32(code).filter(|c| *c != '\0');
    }
    ENTITIES.iter().find(|(n, _)| *n == name).and_then(|(_, c)| char::from_u32(*c))
}

/// Decode character references (`&amp;`, `&#233;`, `&eacute;`). Unknown
/// names stay as written.
pub fn decode_entities(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.char_indices().take(12).find(|(_, c)| *c == ';').map(|(j, _)| j);
        match end.and_then(|j| entity(&after[..j]).map(|c| (j, c))) {
            Some((j, c)) => {
                out.push(c);
                rest = &after[j + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Rewrite named entities XML does not know into numeric references, so a
/// strict XML parser (roxmltree) accepts XHTML navigation documents.
pub fn xmlify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.char_indices().take(12).find(|(_, c)| *c == ';').map(|(j, _)| j);
        match end {
            Some(j) => {
                let name = &after[..j];
                if name.starts_with('#') || matches!(name, "amp" | "lt" | "gt" | "quot" | "apos") {
                    out.push('&');
                    out.push_str(name);
                    out.push(';');
                } else if let Some(c) = entity(name) {
                    out.push_str(&format!("&#{};", c as u32));
                } else {
                    out.push(' ');
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push_str("&amp;");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn escape_attr(s: &str) -> String {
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

/* ── Tokenizer ────────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq)]
pub enum Token<'a> {
    /// Raw text (entities not decoded yet).
    Text(&'a str),
    /// CDATA content (literal text).
    CData(&'a str),
    Start { name: String, attrs: Vec<(String, String)>, self_closing: bool },
    End(String),
}

/// Split markup into tokens. Comments, doctypes and processing instructions
/// are dropped. Never fails: a stray `<` is text.
pub fn tokenize<'a>(src: &'a str) -> Vec<Token<'a>> {
    let mut out = Vec::new();
    let b = src.as_bytes();
    let mut i = 0;
    let mut text_start = 0;
    let flush = |out: &mut Vec<Token<'a>>, from: usize, to: usize| {
        if to > from {
            out.push(Token::Text(&src[from..to]));
        }
    };
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &src[i..];
        if rest.starts_with("<!--") {
            flush(&mut out, text_start, i);
            let end = rest.find("-->").map(|j| i + j + 3).unwrap_or(b.len());
            i = end;
            text_start = i;
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            flush(&mut out, text_start, i);
            let body_start = i + 9;
            let end = src[body_start..].find("]]>").map(|j| body_start + j).unwrap_or(b.len());
            out.push(Token::CData(&src[body_start..end]));
            i = (end + 3).min(b.len());
            text_start = i;
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            flush(&mut out, text_start, i);
            let end = rest.find('>').map(|j| i + j + 1).unwrap_or(b.len());
            i = end;
            text_start = i;
            continue;
        }
        let next = b.get(i + 1).copied().unwrap_or(b' ');
        if next == b'/' {
            // End tag.
            let name_start = i + 2;
            let mut j = name_start;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || matches!(b[j], b':' | b'-' | b'_')) {
                j += 1;
            }
            if j == name_start {
                i += 1;
                continue;
            }
            flush(&mut out, text_start, i);
            let name = local_name(&src[name_start..j]);
            let end = src[j..].find('>').map(|k| j + k + 1).unwrap_or(b.len());
            out.push(Token::End(name));
            i = end;
            text_start = i;
            continue;
        }
        if !next.is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        // Start tag.
        flush(&mut out, text_start, i);
        let name_start = i + 1;
        let mut j = name_start;
        while j < b.len() && (b[j].is_ascii_alphanumeric() || matches!(b[j], b':' | b'-' | b'_' | b'.')) {
            j += 1;
        }
        let name = local_name(&src[name_start..j]);
        let mut attrs = Vec::new();
        let mut self_closing = false;
        loop {
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= b.len() {
                break;
            }
            if b[j] == b'>' {
                j += 1;
                break;
            }
            if b[j] == b'/' {
                if b.get(j + 1) == Some(&b'>') {
                    self_closing = true;
                    j += 2;
                    break;
                }
                j += 1;
                continue;
            }
            let an_start = j;
            while j < b.len() && !b[j].is_ascii_whitespace() && !matches!(b[j], b'=' | b'>' | b'/') {
                j += 1;
            }
            let aname = src[an_start..j].to_ascii_lowercase();
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            let mut value = String::new();
            if j < b.len() && b[j] == b'=' {
                j += 1;
                while j < b.len() && b[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < b.len() && (b[j] == b'"' || b[j] == b'\'') {
                    let q = b[j];
                    let vs = j + 1;
                    let ve = src[vs..].bytes().position(|c| c == q).map(|k| vs + k).unwrap_or(b.len());
                    value = decode_entities(&src[vs..ve]).into_owned();
                    j = (ve + 1).min(b.len());
                } else {
                    let vs = j;
                    while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'>' {
                        j += 1;
                    }
                    value = decode_entities(&src[vs..j]).into_owned();
                }
            }
            if !aname.is_empty() {
                attrs.push((aname, value));
            }
        }
        out.push(Token::Start { name, attrs, self_closing });
        i = j;
        text_start = i;
    }
    flush(&mut out, text_start, b.len());
    out
}

/// Lowercased local name (`svg:image` → `image`; `epub:type` is kept whole by
/// the attribute path, which does not call this).
fn local_name(raw: &str) -> String {
    let n = raw.rsplit(':').next().unwrap_or(raw);
    n.to_ascii_lowercase()
}

/* ── Sanitizer ────────────────────────────────────────────── */

const VOID: &[&str] = &["br", "hr", "img", "col", "wbr"];

/// Elements kept as they are.
const KEEP: &[&str] = &[
    "p", "div", "span", "br", "hr", "h1", "h2", "h3", "h4", "h5", "h6", "a", "em", "i", "b",
    "strong", "u", "s", "sub", "sup", "small", "blockquote", "q", "cite", "code", "pre", "kbd",
    "samp", "var", "ul", "ol", "li", "dl", "dt", "dd", "table", "thead", "tbody", "tfoot", "tr",
    "th", "td", "caption", "colgroup", "col", "figure", "figcaption", "img", "section", "article",
    "aside", "header", "footer", "nav", "main", "abbr", "ruby", "rt", "rp", "mark", "del", "ins",
    "wbr", "dfn", "bdi", "bdo", "address", "time",
];

/// Elements renamed to a kept one.
fn rename(name: &str) -> Option<&'static str> {
    Some(match name {
        "center" => "div",
        "big" | "font" | "tt" => "span",
        "strike" => "s",
        "hgroup" | "details" | "summary" => "div",
        _ => return None,
    })
}

/// Elements dropped together with everything inside them.
const DROP: &[&str] = &[
    "head", "script", "style", "title", "noscript", "iframe", "object", "embed", "form", "button",
    "input", "select", "textarea", "audio", "video", "canvas", "template", "applet", "frameset",
    "frame", "link", "meta", "base", "math-annotation", "annotation-xml",
];

/// MathML elements kept (MathML Core plus the LaTeXML output arXiv papers
/// use). `annotation` keeps its TeX text (not rendered; read aloud uses the
/// `alttext`); `annotation-xml` is dropped with its content (it may carry HTML).
pub const MATH_KEEP: &[&str] = &[
    "math", "mrow", "mi", "mo", "mn", "ms", "msup", "msub", "msubsup", "mfrac", "msqrt", "mroot",
    "mtable", "mtr", "mtd", "mtext", "mspace", "mover", "munder", "munderover", "semantics",
    "annotation", "mstyle", "mpadded", "mphantom", "menclose", "merror", "mmultiscripts",
    "mprescripts", "none",
];

/// MathML presentation attributes kept (values checked by [`math_value_ok`]).
const MATH_ATTRS: &[&str] = &[
    "display", "mathvariant", "mathsize", "stretchy", "fence", "separator", "lspace", "rspace",
    "accent", "accentunder", "columnalign", "rowalign", "columnspan", "rowspan", "columnlines",
    "rowlines", "columnspacing", "rowspacing", "frame", "linethickness", "scriptlevel",
    "displaystyle", "notation", "width", "height", "depth", "voffset", "minsize", "maxsize",
    "movablelimits", "symmetric", "largeop", "form", "open", "close", "separators", "align",
    "alttext", "encoding",
];

/// A MathML attribute value: no markup, no URL schemes, short. `alttext`
/// (TeX source) may hold anything printable except angle brackets.
fn math_value_ok(name: &str, v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    if v.len() > 2000 || v.contains(['<', '>']) || l.contains("javascript:") || l.contains("data:") || l.contains("url(") {
        return false;
    }
    match name {
        "alttext" => true,
        "encoding" => v.chars().all(|c| c.is_ascii_alphanumeric() || "/-+.".contains(c)),
        _ => v.len() <= 200 && v.chars().all(|c| c.is_ascii_alphanumeric() || " .%#-+:,".contains(c)),
    }
}

/// How the sanitizer resolves references found in a chapter.
pub trait Resolver {
    /// URL for an image referenced as `href` from this chapter, if it exists.
    fn image(&self, href: &str) -> Option<String>;
    /// Internal link: `(chapter index, fragment)`, or `None` for an external
    /// or unknown target.
    fn link(&self, href: &str) -> Option<(usize, Option<String>)>;
}

/// The id prefix applied to every id and in-book fragment.
pub const ID_PREFIX: &str = "rd-";
/// The class prefix applied to every publisher class.
pub const CLASS_PREFIX: &str = "bk-";

fn is_external(href: &str) -> bool {
    let l = href.trim().to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:")
}

fn push_attr(out: &mut String, name: &str, value: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    out.push_str(&escape_attr(value));
    out.push('"');
}

/// Sanitize a chapter. Only the body is kept (or everything outside `<head>`
/// when there is no body).
pub fn sanitize(src: &str, res: &dyn Resolver) -> String {
    let tokens = tokenize(src);
    let has_body = tokens.iter().any(|t| matches!(t, Token::Start { name, .. } if name == "body"));
    let mut out = String::with_capacity(src.len());
    // Open elements: (name, emitted).
    let mut stack: Vec<(String, bool)> = Vec::new();
    let mut in_body = !has_body;
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            Token::Text(t) => {
                if in_body {
                    out.push_str(&escape_text(&decode_entities(t)));
                }
            }
            Token::CData(t) => {
                if in_body {
                    out.push_str(&escape_text(t));
                }
            }
            Token::Start { name, attrs, self_closing } => {
                if name == "body" {
                    in_body = true;
                    i += 1;
                    continue;
                }
                if name == "html" {
                    i += 1;
                    continue;
                }
                if DROP.contains(&name.as_str()) {
                    if !self_closing {
                        i = skip_element(&tokens, i, name);
                    }
                    i += 1;
                    continue;
                }
                if !in_body {
                    i += 1;
                    continue;
                }
                if name == "svg" {
                    // Cover pages wrap the picture in an SVG: keep its images.
                    let end = if *self_closing { i } else { skip_element(&tokens, i, name) };
                    for t in &tokens[i..=end.min(tokens.len() - 1)] {
                        if let Token::Start { name, attrs, .. } = t {
                            if name == "image" {
                                let href = attrs
                                    .iter()
                                    .find(|(k, _)| k == "xlink:href" || k == "href")
                                    .map(|(_, v)| v.as_str())
                                    .unwrap_or("");
                                if let Some(url) = res.image(href) {
                                    out.push_str("<img class=\"reader-svg-image\"");
                                    push_attr(&mut out, "src", &url);
                                    out.push_str(" alt=\"\">");
                                }
                            }
                        }
                    }
                    i = end + 1;
                    continue;
                }
                if let Some(mtag) = MATH_KEEP.iter().find(|k| **k == name.as_str()).copied() {
                    // MathML: presentation attributes only (no links, styles or handlers).
                    out.push('<');
                    out.push_str(mtag);
                    push_common(&mut out, attrs);
                    for (k, v) in attrs {
                        if MATH_ATTRS.contains(&k.as_str()) && math_value_ok(k, v) && !(k == "encoding" && mtag != "annotation") {
                            push_attr(&mut out, k, v);
                        }
                    }
                    if *self_closing {
                        out.push_str("></");
                        out.push_str(mtag);
                        out.push('>');
                    } else {
                        out.push('>');
                        stack.push((mtag.to_string(), true));
                    }
                    i += 1;
                    continue;
                }
                let tag: Option<&str> = if KEEP.contains(&name.as_str()) {
                    Some(KEEP.iter().find(|k| **k == name.as_str()).copied().unwrap_or("span"))
                } else {
                    rename(name)
                };
                let Some(tag) = tag else {
                    // Unknown element: keep its content.
                    if !self_closing && !VOID.contains(&name.as_str()) {
                        stack.push((name.clone(), false));
                    }
                    i += 1;
                    continue;
                };
                if tag == "img" {
                    let src = attrs.iter().find(|(k, _)| k == "src").map(|(_, v)| v.as_str()).unwrap_or("");
                    if let Some(url) = res.image(src) {
                        out.push_str("<img");
                        push_attr(&mut out, "src", &url);
                        let alt = attrs.iter().find(|(k, _)| k == "alt").map(|(_, v)| v.as_str()).unwrap_or("");
                        push_attr(&mut out, "alt", alt);
                        push_common(&mut out, attrs);
                        out.push('>');
                    }
                    i += 1;
                    continue;
                }
                out.push('<');
                out.push_str(tag);
                push_common(&mut out, attrs);
                match tag {
                    "a" => {
                        let href = attrs.iter().find(|(k, _)| k == "href").map(|(_, v)| v.trim()).unwrap_or("");
                        if is_external(href) {
                            push_attr(&mut out, "href", href);
                            out.push_str(" data-external=\"1\"");
                        } else if !href.is_empty() {
                            if let Some((chapter, frag)) = res.link(href) {
                                out.push_str(" href=\"#\"");
                                push_attr(&mut out, "data-chapter", &chapter.to_string());
                                if let Some(f) = frag {
                                    push_attr(&mut out, "data-anchor", &format!("{ID_PREFIX}{f}"));
                                }
                            }
                        }
                    }
                    "td" | "th" => {
                        for (k, v) in attrs {
                            if (k == "colspan" || k == "rowspan") && v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty() {
                                push_attr(&mut out, k, v);
                            }
                        }
                    }
                    "ol" => {
                        for (k, v) in attrs {
                            if (k == "start" && v.chars().all(|c| c.is_ascii_digit() || c == '-') && !v.is_empty())
                                || (k == "type" && matches!(v.as_str(), "1" | "a" | "A" | "i" | "I"))
                            {
                                push_attr(&mut out, k, v);
                            }
                        }
                    }
                    _ => {}
                }
                if VOID.contains(&tag) {
                    out.push('>');
                } else if *self_closing {
                    out.push_str("></");
                    out.push_str(tag);
                    out.push('>');
                } else {
                    out.push('>');
                    stack.push((tag.to_string(), true));
                }
            }
            Token::End(name) => {
                if name == "body" {
                    in_body = false;
                    i += 1;
                    continue;
                }
                let target = if KEEP.contains(&name.as_str()) || MATH_KEEP.contains(&name.as_str()) { name.as_str() } else { rename(name).unwrap_or(name.as_str()) };
                if let Some(pos) = stack.iter().rposition(|(n, _)| n == target || n == name) {
                    while stack.len() > pos {
                        let (n, emitted) = stack.pop().unwrap();
                        if emitted {
                            out.push_str("</");
                            out.push_str(&n);
                            out.push('>');
                        }
                    }
                }
            }
        }
        i += 1;
    }
    while let Some((n, emitted)) = stack.pop() {
        if emitted {
            out.push_str("</");
            out.push_str(&n);
            out.push('>');
        }
    }
    out
}

/// id, class, lang, dir, title and epub:type, rewritten.
fn push_common(out: &mut String, attrs: &[(String, String)]) {
    for (k, v) in attrs {
        match k.as_str() {
            "id" if !v.trim().is_empty() => push_attr(out, "id", &format!("{ID_PREFIX}{}", v.trim())),
            "class" => {
                let classes: Vec<String> = v
                    .split_whitespace()
                    .filter(|c| c.chars().all(|ch| ch.is_alphanumeric() || ch == '-' || ch == '_'))
                    .map(|c| format!("{CLASS_PREFIX}{c}"))
                    .collect();
                if !classes.is_empty() {
                    push_attr(out, "class", &classes.join(" "));
                }
            }
            "lang" | "xml:lang" if !v.is_empty() && v.len() < 20 => push_attr(out, "lang", v),
            "dir" if matches!(v.as_str(), "ltr" | "rtl" | "auto") => push_attr(out, "dir", v),
            "title" if !v.is_empty() => push_attr(out, "title", v),
            "epub:type" if !v.is_empty() => push_attr(out, "data-epub-type", v),
            _ => {}
        }
    }
}

/// Index of the token that closes the element opened at `start`.
fn skip_element(tokens: &[Token<'_>], start: usize, name: &str) -> usize {
    let mut depth = 0usize;
    for (j, t) in tokens.iter().enumerate().skip(start) {
        match t {
            Token::Start { name: n, self_closing, .. } if n == name && !self_closing => depth += 1,
            Token::End(n) if n == name => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return j;
                }
            }
            _ => {}
        }
    }
    tokens.len().saturating_sub(1)
}

/* ── Text ─────────────────────────────────────────────────── */

/// The browser's `textContent` of sanitized HTML: every text node, decoded,
/// verbatim. Offsets in this string are the book's locations.
pub fn flat_text(sanitized: &str) -> String {
    let mut out = String::new();
    for t in tokenize(sanitized) {
        match t {
            Token::Text(s) => out.push_str(&decode_entities(s)),
            Token::CData(s) => out.push_str(s),
            _ => {}
        }
    }
    out
}

const BLOCKS: &[&str] = &[
    "p", "div", "br", "hr", "h1", "h2", "h3", "h4", "h5", "h6", "li", "blockquote", "pre", "tr",
    "dt", "dd", "figure", "figcaption", "section", "article", "aside", "header", "footer", "table",
    "caption", "ul", "ol", "dl", "img",
];

/// Readable plain text of sanitized HTML: blocks on their own lines,
/// whitespace collapsed. What the assistant reads.
pub fn readable_text(sanitized: &str) -> String {
    let mut out = String::new();
    let tokens = tokenize(sanitized);
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i].clone();
        i += 1;
        match t {
            // A formula reads as its TeX source between dollars (`alttext`),
            // not as the run of glyphs and the annotation.
            Token::Start { ref name, ref attrs, self_closing } if name == "math" => {
                let alt = attrs.iter().find(|(k, _)| k == "alttext").map(|(_, v)| collapse(v)).filter(|v| !v.is_empty());
                let end = if self_closing { i - 1 } else { skip_element(&tokens, i - 1, "math") };
                let text = match alt {
                    Some(a) => a,
                    None => collapse(&tokens[i - 1..=end.min(tokens.len() - 1)].iter().filter_map(|t| match t {
                        Token::Text(s) => Some(decode_entities(s).into_owned()),
                        _ => None,
                    }).collect::<Vec<_>>().join(" ")),
                };
                if !text.is_empty() {
                    if !out.is_empty() && !out.ends_with([' ', '\n']) {
                        out.push(' ');
                    }
                    out.push('$');
                    out.push_str(&text);
                    out.push('$');
                }
                i = end + 1;
            }
            Token::Text(s) => {
                let s = decode_entities(s);
                for (k, part) in s.split(char::is_whitespace).enumerate() {
                    if k > 0 && !out.ends_with([' ', '\n']) && !out.is_empty() {
                        out.push(' ');
                    }
                    out.push_str(part);
                }
            }
            Token::CData(s) => out.push_str(s),
            Token::Start { name, .. } | Token::End(name) if BLOCKS.contains(&name.as_str()) => {
                while out.ends_with(' ') {
                    out.pop();
                }
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                    if !out.ends_with("\n\n") && matches!(name.as_str(), "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre") {
                        out.push('\n');
                    }
                }
            }
            _ => {}
        }
    }
    let mut cleaned = String::with_capacity(out.len());
    let mut newlines = 0;
    for c in out.trim().chars() {
        if c == '\n' {
            newlines += 1;
            if newlines <= 2 {
                cleaned.push(c);
            }
        } else {
            newlines = 0;
            cleaned.push(c);
        }
    }
    cleaned
}

/// The first heading's text in sanitized HTML, if any.
pub fn first_heading(sanitized: &str) -> Option<String> {
    let tokens = tokenize(sanitized);
    let mut inside: Option<String> = None;
    let mut text = String::new();
    for t in tokens {
        match t {
            Token::Start { name, .. } if inside.is_none() && matches!(name.as_str(), "h1" | "h2" | "h3") => {
                inside = Some(name);
            }
            Token::End(name) if inside.as_deref() == Some(name.as_str()) => {
                let s = collapse(&text);
                if !s.is_empty() {
                    return Some(s);
                }
                inside = None;
                text.clear();
            }
            Token::Text(s) if inside.is_some() => {
                text.push_str(&decode_entities(s));
                text.push(' ');
            }
            _ => {}
        }
    }
    None
}

/// Strip tags from a fragment (an OPF description) and collapse whitespace.
pub fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    for t in tokenize(s) {
        match t {
            Token::Text(x) => out.push_str(&decode_entities(x)),
            Token::CData(x) => out.push_str(x),
            Token::Start { name, .. } | Token::End(name) if BLOCKS.contains(&name.as_str()) => out.push(' '),
            _ => {}
        }
    }
    collapse(&out)
}

pub fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct R;
    impl Resolver for R {
        fn image(&self, href: &str) -> Option<String> {
            if href.is_empty() { None } else { Some(format!("/res?p={href}")) }
        }
        fn link(&self, href: &str) -> Option<(usize, Option<String>)> {
            let (path, frag) = href.split_once('#').map(|(a, b)| (a, Some(b.to_string()))).unwrap_or((href, None));
            if path == "ch2.xhtml" || path.is_empty() { Some((2, frag)) } else { None }
        }
    }

    #[test]
    fn entities_decode() {
        assert_eq!(decode_entities("a &amp; b &eacute; &#233; &#xE9; &bogus; &"), "a & b é é é &bogus; &");
        assert_eq!(xmlify("&nbsp;&amp;&mdash;&zz;"), "&#160;&amp;&#8212; ");
    }

    #[test]
    fn scripts_styles_and_handlers_are_removed() {
        let src = r#"<?xml version="1.0"?><!DOCTYPE html><html><head><title>T</title><style>p{}</style></head>
<body onload="x()"><p class="first big" style="color:red" onclick="evil()" id="p1">Hi <script>alert(1)</script><b>there</b></p>
<iframe src="x"><p>in</p></iframe><foo:bar>kept</foo:bar><p/></body></html>"#;
        let out = sanitize(src, &R);
        assert!(!out.contains("script") && !out.contains("alert") && !out.contains("onclick") && !out.contains("style"));
        assert!(!out.contains("<title") && !out.contains("in</p>"));
        assert!(out.contains(r#"<p class="bk-first bk-big" id="rd-p1">Hi <b>there</b></p>"#), "{out}");
        assert!(out.contains("kept"));
        assert!(out.contains("<p></p>"));
    }

    #[test]
    fn links_and_images_are_rewritten() {
        let src = r#"<body><a href="ch2.xhtml#n1">note</a> <a href="https://x.org">web</a> <a href="javascript:bad()">js</a>
<img src="../img/a.png" alt="A"/><svg><image xlink:href="cover.jpg"/></svg></body>"#;
        let out = sanitize(src, &R);
        assert!(out.contains(r##"<a href="#" data-chapter="2" data-anchor="rd-n1">note</a>"##), "{out}");
        assert!(out.contains(r#"href="https://x.org" data-external="1""#));
        assert!(!out.contains("javascript"));
        assert!(out.contains(r#"<img src="/res?p=../img/a.png" alt="A">"#));
        assert!(out.contains(r#"src="/res?p=cover.jpg""#));
    }

    #[test]
    fn flat_text_matches_text_content() {
        let out = sanitize("<body><p>A &amp; B</p>\n<p>C&nbsp;D</p></body>", &R);
        assert_eq!(flat_text(&out), "A & B\nC\u{a0}D");
        assert_eq!(readable_text(&out), "A & B\n\nC D");
    }

    #[test]
    fn unbalanced_markup_is_closed() {
        let out = sanitize("<body><div><p>open <em>em</div> after</body>", &R);
        assert_eq!(out, "<div><p>open <em>em</em></p></div> after");
    }

    #[test]
    fn headings_found() {
        assert_eq!(first_heading("<h2>Chapter <i>One</i></h2><p>x</p>").as_deref(), Some("Chapter One"));
        assert_eq!(strip_tags("<p>Hello <b>world</b></p><p>again</p>"), "Hello world again");
    }

    #[test]
    fn mathml_is_kept_and_cleaned() {
        let src = r#"<body><p>Let <math id="m1" alttext="x^{2}" display="inline" onclick="evil()" href="javascript:bad()" style="color:red"><semantics><msup><mi mathvariant="normal" xlink:href="javascript:x()">x</mi><mn>2</mn></msup><annotation encoding="application/x-tex">x^{2}</annotation><annotation-xml encoding="text/html"><a href="javascript:z()">bad</a></annotation-xml></semantics></math> be.</p>
<m:math><m:mfrac linethickness="0"><m:mi>a</m:mi><m:mi>b</m:mi></m:mfrac><maction actiontype="toggle"><mi>c</mi></maction><script>alert(1)</script></m:math><math><mi mathvariant="url(javascript:x)">y</mi><none/></math></body>"#;
        let out = sanitize(src, &R);
        assert!(out.contains(r#"<math id="rd-m1" alttext="x^{2}" display="inline"><semantics><msup><mi mathvariant="normal">x</mi><mn>2</mn></msup><annotation encoding="application/x-tex">x^{2}</annotation></semantics></math>"#), "{out}");
        assert!(!out.contains("javascript") && !out.contains("onclick") && !out.contains("style") && !out.contains("alert") && !out.contains("annotation-xml"), "{out}");
        assert!(out.contains(r#"<math><mfrac linethickness="0"><mi>a</mi><mi>b</mi></mfrac><mi>c</mi></math>"#), "{out}");
        assert!(out.contains("<math><mi>y</mi><none></none></math>"), "{out}");
        // The assistant reads the TeX source; textContent keeps every text node.
        assert_eq!(readable_text(&out).lines().next().unwrap(), "Let $x^{2}$ be.");
        assert!(flat_text(&out).starts_with("Let x2x^{2} be."));
    }
}
