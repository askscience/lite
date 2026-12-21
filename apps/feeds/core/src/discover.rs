//! Feed autodiscovery (`<link rel="alternate">` in a page head) and OPML
//! import/export.

use crate::html::{self, Token};

/// One feed a page advertises.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub url: String,
    pub title: String,
}

const FEED_TYPES: &[&str] = &[
    "application/rss+xml", "application/atom+xml", "application/feed+json", "application/rdf+xml", "application/json",
    "text/xml", "application/xml",
];

/// Paths tried when a page advertises nothing.
pub const COMMON_PATHS: &[&str] = &["/feed", "/rss", "/feed.xml", "/rss.xml", "/atom.xml", "/index.xml", "/feed/", "/rss/"];

/// The feeds a page advertises, resolved against `page_url` (and `<base>`).
pub fn candidates(page: &str, page_url: &str) -> Vec<Candidate> {
    let mut base = url::Url::parse(page_url).ok();
    let mut out: Vec<Candidate> = Vec::new();
    for tok in html::tokenize(page) {
        match tok {
            Token::Start { name, attrs, .. } if name == "base" => {
                if let Some(b) = html::attr(&attrs, "href").and_then(|h| html::absolute_url(h, base.as_ref())) {
                    base = url::Url::parse(&b).ok();
                }
            }
            Token::Start { name, attrs, .. } if name == "link" => {
                let rel = html::attr(&attrs, "rel").unwrap_or("").to_ascii_lowercase();
                let ty = html::attr(&attrs, "type").unwrap_or("").to_ascii_lowercase();
                if !rel.split_whitespace().any(|r| r == "alternate") || !FEED_TYPES.contains(&ty.as_str()) {
                    continue;
                }
                // `application/json` alternates are often oEmbed/API links.
                let href = html::attr(&attrs, "href").unwrap_or("");
                if ty == "application/json" && (href.contains("oembed") || href.contains("wp-json")) {
                    continue;
                }
                let title = html::attr(&attrs, "title").unwrap_or("").trim();
                // Comment feeds are rarely what the user wants.
                if title.to_ascii_lowercase().contains("comment") || href.contains("/comments/") {
                    continue;
                }
                if let Some(u) = html::absolute_url(href, base.as_ref()) {
                    if !out.iter().any(|c| c.url == u) {
                        out.push(Candidate { url: u, title: html::inline_text(title) });
                    }
                }
            }
            Token::End { name } if name == "head" => break,
            _ => {}
        }
    }
    out
}

/* ── OPML ───────────────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq)]
pub struct OpmlFeed {
    pub url: String,
    pub title: String,
    pub site_url: String,
    /// The folder (top-level outline) it sat in, or "".
    pub folder: String,
}

/// Feeds in an OPML document. Nested outlines become the top-level folder.
pub fn parse_opml(text: &str) -> Result<Vec<OpmlFeed>, String> {
    let fixed = html::fix_xml_entities(text.trim_start_matches('\u{feff}').trim_start());
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(&fixed, opts).map_err(|e| format!("not a valid OPML file: {e}"))?;
    let body = doc
        .root_element()
        .children()
        .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("body"))
        .ok_or("OPML file without a body")?;
    let mut out = Vec::new();
    fn walk(n: roxmltree::Node, folder: &str, out: &mut Vec<OpmlFeed>) {
        for o in n.children().filter(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case("outline")) {
            let title = o.attribute("title").or_else(|| o.attribute("text")).unwrap_or("").trim().to_string();
            if let Some(url) = o.attribute("xmlUrl").or_else(|| o.attribute("xmlurl")).filter(|u| !u.trim().is_empty()) {
                out.push(OpmlFeed {
                    url: url.trim().to_string(),
                    title: title.clone(),
                    site_url: o.attribute("htmlUrl").unwrap_or("").to_string(),
                    folder: folder.to_string(),
                });
            }
            let sub = if folder.is_empty() && o.attribute("xmlUrl").is_none() { title.as_str() } else { folder };
            walk(o, sub, out);
        }
    }
    walk(body, "", &mut out);
    Ok(out)
}

/// An OPML 2.0 document for `feeds` (folder "" = top level).
pub fn write_opml(title: &str, feeds: &[OpmlFeed]) -> String {
    let e = html::escape;
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n");
    out.push_str(&format!(
        "  <head>\n    <title>{}</title>\n    <dateCreated>{}</dateCreated>\n  </head>\n  <body>\n",
        e(title),
        chrono::Utc::now().to_rfc2822()
    ));
    let line = |f: &OpmlFeed, indent: &str| {
        format!(
            "{indent}<outline type=\"rss\" text=\"{0}\" title=\"{0}\" xmlUrl=\"{1}\" htmlUrl=\"{2}\"/>\n",
            e(&f.title),
            e(&f.url),
            e(&f.site_url)
        )
    };
    for f in feeds.iter().filter(|f| f.folder.is_empty()) {
        out.push_str(&line(f, "    "));
    }
    let mut folders: Vec<&str> = feeds.iter().map(|f| f.folder.as_str()).filter(|f| !f.is_empty()).collect();
    folders.dedup();
    let mut seen = std::collections::HashSet::new();
    for folder in folders {
        if !seen.insert(folder) {
            continue;
        }
        out.push_str(&format!("    <outline text=\"{0}\" title=\"{0}\">\n", e(folder)));
        for f in feeds.iter().filter(|f| f.folder == folder) {
            out.push_str(&line(f, "      "));
        }
        out.push_str("    </outline>\n");
    }
    out.push_str("  </body>\n</opml>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_alternate_links() {
        let page = r#"<html><head><base href="https://ex.com/blog/">
            <link rel="alternate" type="application/rss+xml" title="Posts" href="feed.xml">
            <link rel="alternate" type="application/rss+xml" title="Comments" href="/comments/feed">
            <link rel="alternate" type="application/json+oembed" href="/oembed">
            <link rel="stylesheet" href="x.css"></head><body><link rel="alternate" type="application/atom+xml" href="/late"></body></html>"#;
        let c = candidates(page, "https://ex.com/");
        assert_eq!(c, vec![Candidate { url: "https://ex.com/blog/feed.xml".into(), title: "Posts".into() }]);
    }

    #[test]
    fn opml_round_trip() {
        let feeds = vec![
            OpmlFeed { url: "https://a.ex/rss".into(), title: "A & co".into(), site_url: "https://a.ex/".into(), folder: "".into() },
            OpmlFeed { url: "https://b.ex/rss".into(), title: "B".into(), site_url: "".into(), folder: "Tech".into() },
        ];
        let text = write_opml("Feeds", &feeds);
        assert_eq!(parse_opml(&text).unwrap(), feeds);
    }

    #[test]
    fn opml_nested_folders_flatten() {
        let text = r#"<opml version="1.0"><body><outline text="News"><outline text="Sub">
            <outline text="X" xmlUrl="https://x.ex/feed"/></outline></outline></body></opml>"#;
        let f = parse_opml(text).unwrap();
        assert_eq!(f[0].folder, "News");
        assert_eq!(f[0].title, "X");
    }
}
