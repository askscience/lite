//! Markdown books: a small CommonMark subset rendered to safe HTML.
//!
//! Headings, paragraphs, emphasis, inline code, fenced code, block quotes,
//! lists, rules, links (web addresses only) and pictures next to the file.
//! Raw HTML in the source is shown as text, never interpreted. A document
//! with several top-level headings is cut into chapters at them.

use crate::book::percent_encode;
use crate::html::escape_text;

#[derive(Debug, Clone, Default)]
pub struct Part {
    pub title: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, Default)]
pub struct Doc {
    pub title: Option<String>,
    pub author: Option<String>,
    pub parts: Vec<Part>,
}

fn heading(line: &str) -> Option<(usize, String)> {
    let t = line.trim_end();
    let level = t.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&level) && t[level..].starts_with(' ') {
        Some((level, t[level..].trim().trim_end_matches('#').trim().to_string()))
    } else {
        None
    }
}

/// Front matter, the title and the chapter cuts.
pub fn split(text: &str) -> Doc {
    let mut doc = Doc::default();
    let mut body = text;
    if let Some(rest) = text.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            for line in rest[..end].lines() {
                if let Some((k, v)) = line.split_once(':') {
                    let v = v.trim().trim_matches('"').trim_matches('\'').to_string();
                    match k.trim() {
                        "title" if !v.is_empty() => doc.title = Some(v),
                        "author" if !v.is_empty() => doc.author = Some(v),
                        _ => {}
                    }
                }
            }
            body = rest[end + 4..].trim_start_matches(['-', '\n']);
        }
    }
    // Headings outside code fences.
    let mut fence = false;
    let mut heads: Vec<(usize, usize, String)> = Vec::new(); // (line, level, text)
    let lines: Vec<&str> = body.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        if l.trim_start().starts_with("```") {
            fence = !fence;
            continue;
        }
        if !fence {
            if let Some((lv, t)) = heading(l) {
                heads.push((i, lv, t));
            }
        }
    }
    let h1: Vec<_> = heads.iter().filter(|h| h.1 == 1).collect();
    if doc.title.is_none() {
        doc.title = h1.first().map(|h| h.2.clone());
    }
    // Cut at the top level that repeats: several `#`, else several `##`.
    let cut_level = if h1.len() >= 2 { Some(1) } else if heads.iter().filter(|h| h.1 == 2).count() >= 2 { Some(2) } else { None };
    let Some(level) = cut_level else {
        doc.parts.push(Part { title: None, body: body.to_string() });
        return doc;
    };
    let cuts: Vec<usize> = heads.iter().filter(|h| h.1 == level).map(|h| h.0).collect();
    let mut bounds = cuts.clone();
    if bounds[0] > 0 {
        bounds.insert(0, 0);
    }
    bounds.push(lines.len());
    for w in bounds.windows(2) {
        let chunk = lines[w[0]..w[1]].join("\n");
        if chunk.trim().is_empty() {
            continue;
        }
        let title = if cuts.contains(&w[0]) { heading(lines[w[0]]).map(|h| h.1) } else { None };
        doc.parts.push(Part { title, body: chunk });
    }
    doc
}

fn safe_url(u: &str) -> bool {
    let l = u.trim().to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:")
}

/// Inline markup of one paragraph's text.
fn inline(s: &str, image: &dyn Fn(&str) -> Option<String>) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut em = false;
    let mut strong = false;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() && chars[i + 1].is_ascii_punctuation() {
            out.push_str(&escape_text(&chars[i + 1].to_string()));
            i += 2;
            continue;
        }
        if c == '`' {
            if let Some(end) = chars[i + 1..].iter().position(|x| *x == '`') {
                let code: String = chars[i + 1..i + 1 + end].iter().collect();
                out.push_str("<code>");
                out.push_str(&escape_text(&code));
                out.push_str("</code>");
                i += end + 2;
                continue;
            }
        }
        let is_img = c == '!' && chars.get(i + 1) == Some(&'[');
        if c == '[' || is_img {
            let start = if is_img { i + 2 } else { i + 1 };
            if let Some(close) = chars[start..].iter().position(|x| *x == ']').map(|p| p + start) {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = chars[close + 2..].iter().position(|x| *x == ')').map(|p| p + close + 2) {
                        let label: String = chars[start..close].iter().collect();
                        let url: String = chars[close + 2..end].iter().collect();
                        let url = url.split_whitespace().next().unwrap_or("").to_string();
                        if is_img {
                            if let Some(p) = image(&url) {
                                out.push_str(&format!("<img data-md-src=\"{}\" alt=\"{}\">", percent_encode(&p), crate::html::escape_attr(&label)));
                            } else {
                                out.push_str(&escape_text(&label));
                            }
                        } else if safe_url(&url) {
                            out.push_str(&format!("<a href=\"{}\" data-external=\"1\">{}</a>", crate::html::escape_attr(&url), inline(&label, image)));
                        } else {
                            out.push_str(&inline(&label, image));
                        }
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        if (c == '*' || c == '_') && chars.get(i + 1) == Some(&c) {
            out.push_str(if strong { "</strong>" } else { "<strong>" });
            strong = !strong;
            i += 2;
            continue;
        }
        if c == '*' || (c == '_' && (i == 0 || !chars[i - 1].is_alphanumeric() || em)) {
            let opens = !em && chars.get(i + 1).map(|n| !n.is_whitespace()).unwrap_or(false);
            if em || opens {
                out.push_str(if em { "</em>" } else { "<em>" });
                em = !em;
                i += 1;
                continue;
            }
        }
        if c == '~' && chars.get(i + 1) == Some(&'~') {
            // Strikethrough pairs are rare in books: drop the markers.
            i += 2;
            continue;
        }
        out.push_str(&escape_text(&c.to_string()));
        i += 1;
    }
    if em {
        out.push_str("</em>");
    }
    if strong {
        out.push_str("</strong>");
    }
    out
}

fn list_item(line: &str) -> Option<(bool, &str)> {
    let t = line.trim_start();
    for m in ["- ", "* ", "+ "] {
        if let Some(r) = t.strip_prefix(m) {
            return Some((false, r));
        }
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < 10 {
        let r = &t[digits..];
        if let Some(r) = r.strip_prefix(". ").or_else(|| r.strip_prefix(") ")) {
            return Some((true, r));
        }
    }
    None
}

/// Render markdown to HTML. `image` maps a picture's address to a path next
/// to the document (or refuses it).
pub fn render(src: &str, image: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0;
    let mut para: Vec<&str> = Vec::new();
    let flush = |para: &mut Vec<&str>, out: &mut String| {
        if !para.is_empty() {
            let text = para.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ");
            out.push_str("<p>");
            out.push_str(&inline(&text, image));
            out.push_str("</p>\n");
            para.clear();
        }
    };
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t.is_empty() {
            flush(&mut para, &mut out);
            i += 1;
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            flush(&mut para, &mut out);
            let fence = &t[..3];
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with(fence) {
                code.push(lines[i]);
                i += 1;
            }
            i += 1;
            out.push_str("<pre><code>");
            out.push_str(&escape_text(&code.join("\n")));
            out.push_str("</code></pre>\n");
            continue;
        }
        if let Some((lv, text)) = heading(line) {
            flush(&mut para, &mut out);
            out.push_str(&format!("<h{lv}>{}</h{lv}>\n", inline(&text, image)));
            i += 1;
            continue;
        }
        if (t.chars().all(|c| c == '-' || c == ' ') || t.chars().all(|c| c == '*' || c == ' ') || t.chars().all(|c| c == '_' || c == ' '))
            && t.chars().filter(|c| !c.is_whitespace()).count() >= 3
        {
            flush(&mut para, &mut out);
            out.push_str("<hr>\n");
            i += 1;
            continue;
        }
        if t.starts_with('>') {
            flush(&mut para, &mut out);
            let mut quoted = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                let l = lines[i].trim_start().trim_start_matches('>');
                quoted.push(l.strip_prefix(' ').unwrap_or(l));
                i += 1;
            }
            out.push_str("<blockquote>\n");
            out.push_str(&render(&quoted.join("\n"), image));
            out.push_str("</blockquote>\n");
            continue;
        }
        if let Some((ordered, _)) = list_item(line) {
            if para.is_empty() {
                let tag = if ordered { "ol" } else { "ul" };
                out.push_str(&format!("<{tag}>\n"));
                while i < lines.len() {
                    match list_item(lines[i]) {
                        Some((o, item)) if o == ordered => {
                            let mut text = item.trim().to_string();
                            i += 1;
                            // Continuation lines (indented, not a new item).
                            while i < lines.len() && !lines[i].trim().is_empty() && list_item(lines[i]).is_none() && lines[i].starts_with([' ', '\t']) {
                                text.push(' ');
                                text.push_str(lines[i].trim());
                                i += 1;
                            }
                            out.push_str("<li>");
                            out.push_str(&inline(&text, image));
                            out.push_str("</li>\n");
                        }
                        _ => break,
                    }
                }
                out.push_str(&format!("</{tag}>\n"));
                continue;
            }
        }
        para.push(line);
        i += 1;
    }
    flush(&mut para, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> String {
        render(s, &|p| if p.starts_with("http") { None } else { Some(p.to_string()) })
    }

    #[test]
    fn blocks_and_inlines() {
        let h = r("# Title\n\nSome *em* and **strong** `c<d>` [web](https://x.org) [bad](javascript:x)\nmore\n\n- a\n- b\n\n1. one\n\n> quoted\n\n```\n<b>raw</b>\n```\n\n---\n\n<script>x</script>");
        assert!(h.contains("<h1>Title</h1>"));
        assert!(h.contains("<p>Some <em>em</em> and <strong>strong</strong> <code>c&lt;d&gt;</code> <a href=\"https://x.org\" data-external=\"1\">web</a> bad more</p>"), "{h}");
        assert!(h.contains("<ul>\n<li>a</li>\n<li>b</li>\n</ul>"));
        assert!(h.contains("<ol>\n<li>one</li>\n</ol>"));
        assert!(h.contains("<blockquote>\n<p>quoted</p>\n</blockquote>"));
        assert!(h.contains("<pre><code>&lt;b&gt;raw&lt;/b&gt;</code></pre>"));
        assert!(h.contains("<hr>"));
        assert!(h.contains("&lt;script&gt;"));
        assert!(!h.contains("<script>"));
    }

    #[test]
    fn images_go_through_the_resolver() {
        assert!(r("![a b](pics/xè.png)").contains(r#"<img data-md-src="pics/x%C3%A8.png" alt="a b">"#));
        assert_eq!(r("![remote](https://x/y.png)"), "<p>remote</p>\n");
    }

    #[test]
    fn split_at_repeated_headings() {
        let d = split("---\ntitle: \"Front\"\nauthor: Me\n---\n# A\n\nx\n\n```\n# not\n```\n# B\n\ny\n");
        assert_eq!(d.title.as_deref(), Some("Front"));
        assert_eq!(d.author.as_deref(), Some("Me"));
        assert_eq!(d.parts.len(), 2);
        assert_eq!(d.parts[1].title.as_deref(), Some("B"));
        let one = split("Just text\n\n## only one\n");
        assert_eq!(one.parts.len(), 1);
    }
}
