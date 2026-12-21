//! Publisher stylesheets, made safe for the window.
//!
//! A book's CSS is applied only inside the reading page and only for what
//! does not fight the reader's own settings: every selector is scoped under
//! `.reader-pub`, classes and ids get the prefixes the HTML sanitizer gives
//! them, and declarations that set colours, backgrounds, fonts, line height,
//! positioning or load anything (`url(...)`) are dropped. `@import`,
//! `@font-face` and every other at-rule except `@media` and `@supports` go.

use crate::html::{CLASS_PREFIX, ID_PREFIX};

pub const SCOPE: &str = ".reader-pub";

/// Properties a publisher may not set (the reader's theme and typography
/// win), compared by prefix.
const BLOCKED: &[&str] = &[
    "color", "background", "font-family", "font-size", "line-height", "position", "z-index",
    "top", "left", "right", "bottom", "behavior", "-moz-binding", "content", "cursor",
    "pointer-events", "filter", "opacity", "transform", "animation", "transition", "height",
    "max-height", "min-height", "column", "columns", "widows", "orphans", "overflow",
];

fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("*/") {
            Some(j) => rest = &rest[i + 2 + j + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Index of the `}` matching the `{` at `open`.
fn matching_brace(s: &[u8], open: usize) -> usize {
    let mut depth = 0usize;
    let mut quote = 0u8;
    for (i, &c) in s.iter().enumerate().skip(open) {
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
            continue;
        }
        match c {
            b'"' | b'\'' => quote = c,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    s.len()
}

pub fn sanitize_css(src: &str) -> String {
    let src = strip_comments(src);
    let mut out = String::new();
    rules(&src, &mut out, 0);
    out
}

fn rules(src: &str, out: &mut String, depth: usize) {
    let b = src.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b';') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let Some(rel) = src[i..].find(['{', ';']) else { break };
        let head_end = i + rel;
        let head = src[i..head_end].trim();
        if b[head_end] == b';' {
            // A statement at-rule (@import, @charset, @namespace): dropped.
            i = head_end + 1;
            continue;
        }
        let close = matching_brace(b, head_end);
        let body = &src[(head_end + 1).min(b.len())..close.min(b.len())];
        i = close + 1;
        if let Some(at) = head.strip_prefix('@') {
            let kw = at.split(|c: char| c.is_whitespace() || c == '(').next().unwrap_or("").to_ascii_lowercase();
            if (kw == "media" || kw == "supports") && depth < 3 && !head.contains(['<', '{', '}']) {
                let mut inner = String::new();
                rules(body, &mut inner, depth + 1);
                if !inner.is_empty() {
                    out.push_str(head);
                    out.push_str(" {\n");
                    out.push_str(&inner);
                    out.push_str("}\n");
                }
            }
            continue;
        }
        let decls = declarations(body);
        if decls.is_empty() || head.is_empty() {
            continue;
        }
        let selectors: Vec<String> = split_top(head, b',').into_iter().filter_map(|s| scope_selector(&s)).collect();
        if selectors.is_empty() {
            continue;
        }
        out.push_str(&selectors.join(", "));
        out.push_str(" { ");
        out.push_str(&decls);
        out.push_str(" }\n");
    }
}

/// Split on `sep` outside brackets, parentheses and quotes.
fn split_top(s: &str, sep: u8) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut quote = 0u8;
    let mut start = 0;
    for (i, &c) in s.as_bytes().iter().enumerate() {
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
            continue;
        }
        match c {
            b'"' | b'\'' => quote = c,
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            _ if c == sep && depth == 0 => {
                parts.push(s[start..i].to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(s[start..].to_string());
    parts
}

fn declarations(body: &str) -> String {
    let mut kept = Vec::new();
    for decl in split_top(body, b';') {
        let Some((prop, value)) = decl.split_once(':') else { continue };
        let prop = prop.trim().to_ascii_lowercase();
        let value = value.trim();
        if prop.is_empty() || value.is_empty() || !prop.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            continue;
        }
        let lv = value.to_ascii_lowercase();
        if lv.contains("url(") || lv.contains("expression") || lv.contains("javascript:") || value.contains(['{', '}', '<']) {
            continue;
        }
        if BLOCKED.iter().any(|b| prop == *b || prop.starts_with(&format!("{b}-"))) {
            continue;
        }
        kept.push(format!("{prop}: {value};"));
    }
    kept.join(" ")
}

/// Scope one selector under [`SCOPE`] with the sanitizer's prefixes.
fn scope_selector(sel: &str) -> Option<String> {
    let sel = sel.trim();
    if sel.is_empty() || sel.contains(['<', '{', '}', '@']) {
        return None;
    }
    let b = sel.as_bytes();
    let mut out = String::with_capacity(sel.len() + 16);
    let mut i = 0;
    let mut bracket = 0;
    let mut at_token_start = true;
    while i < b.len() {
        let c = b[i];
        if bracket > 0 {
            if c == b']' {
                bracket -= 1;
            }
            out.push(c as char);
            i += 1;
            continue;
        }
        match c {
            b'[' => {
                bracket += 1;
                out.push('[');
                i += 1;
                at_token_start = false;
            }
            b'.' | b'#' => {
                out.push(c as char);
                out.push_str(if c == b'.' { CLASS_PREFIX } else { ID_PREFIX });
                i += 1;
                at_token_start = false;
            }
            b' ' | b'>' | b'+' | b'~' | b'(' | b',' => {
                out.push(c as char);
                i += 1;
                at_token_start = true;
            }
            _ if at_token_start && c.is_ascii_alphabetic() => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-' || b[i] == b'|' || b[i] == b'_') {
                    i += 1;
                }
                let word = &sel[start..i];
                let lw = word.to_ascii_lowercase();
                if lw == "html" || lw == "body" {
                    out.push_str(SCOPE);
                } else {
                    out.push_str(word);
                }
                at_token_start = false;
            }
            _ => {
                // Pseudo-classes and the rest: copied, and a character
                // whose bytes are not ASCII is copied whole.
                let ch = sel[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
                at_token_start = false;
            }
        }
    }
    let scoped = out.trim().to_string();
    if scoped.starts_with(SCOPE) {
        Some(scoped)
    } else {
        Some(format!("{SCOPE} {scoped}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_scoped_and_filtered() {
        let css = r#"@import url(x.css); @charset "utf-8";
/* c */ body { margin: 0; color: red; font-family: Foo }
p.first, h1 > .x { text-indent: 1em; background: url(evil.png); line-height: 1.2 }
#cover img[src$=".jpg"] { width: 100% }
@font-face { font-family: X; src: url(x.ttf) }
@media screen and (min-width: 30em) { .wide { margin-left: 2em } }
a:hover{text-decoration:underline}"#;
        let out = sanitize_css(css);
        assert!(!out.contains("import") && !out.contains("url(") && !out.contains("font-face"));
        assert!(out.contains(".reader-pub { margin: 0; }"), "{out}");
        assert!(out.contains(".reader-pub p.bk-first, .reader-pub h1 > .bk-x { text-indent: 1em; }"), "{out}");
        assert!(out.contains(r#".reader-pub #rd-cover img[src$=".jpg"] { width: 100%; }"#), "{out}");
        assert!(out.contains("@media screen and (min-width: 30em) {\n.reader-pub .bk-wide { margin-left: 2em; }"), "{out}");
        assert!(out.contains(".reader-pub a:hover { text-decoration: underline; }"));
    }
}
