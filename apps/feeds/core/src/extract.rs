//! Full-text extraction for feeds that only carry a teaser: fetch the
//! article page and keep its main content, in the spirit of Readability.
//!
//! The page is parsed into a tolerant tree ([`crate::html::Tree`]);
//! boilerplate (navigation, comments, sharing, ads) is skipped by tag and
//! class names; the article is the deepest element holding most of the
//! page's readable paragraphs (see [`extract`]). The result goes through the
//! sanitizer like any feed content.

use crate::html::{self, Tree};

const SKIP_TAGS: &[&str] = &[
    "script", "style", "noscript", "nav", "header", "footer", "aside", "form", "button", "select", "iframe", "svg",
    "template", "menu", "dialog",
];
const NEGATIVE: &[&str] = &[
    "comment", "sidebar", "footer", "footnote", "nav", "menu", "share", "social", "related", "promo", "advert",
    "banner", "cookie", "newsletter", "subscribe", "breadcrumb", "masthead", "popup", "modal", "widget", "sponsor",
    "outbrain", "taboola", "tags", "author-bio", "paywall",
];
/// Class names that keep an element even when a negative word matches
/// ("containerwithsidebar" holds the article, not just the sidebar).
const POSITIVE: &[&str] = &[
    "article", "content", "entry", "post", "story", "main", "body", "text", "blog", "container", "wrap", "layout", "column", "page",
];

fn class_id(tree: &Tree, id: usize) -> String {
    let a = tree.attrs(id);
    format!("{} {}", html::attr(a, "class").unwrap_or(""), html::attr(a, "id").unwrap_or("")).to_ascii_lowercase()
}

fn is_unlikely(tree: &Tree, id: usize) -> bool {
    let name = tree.name(id);
    if SKIP_TAGS.contains(&name) {
        return true;
    }
    if matches!(name, "body" | "article" | "main" | "#root" | "html") {
        return false;
    }
    let ci = class_id(tree, id);
    if ci.trim().is_empty() {
        return false;
    }
    let neg = NEGATIVE.iter().any(|n| ci.contains(n));
    let pos = POSITIVE.iter().any(|p| ci.contains(p));
    let hidden = html::attr(tree.attrs(id), "hidden").is_some() || html::attr(tree.attrs(id), "aria-hidden") == Some("true");
    hidden || (neg && !pos)
}

/// The skip set: every node under an unlikely element.
fn skipped(tree: &Tree) -> Vec<bool> {
    let mut skip = vec![false; tree.nodes.len()];
    for id in 0..tree.nodes.len() {
        let parent = tree.parent[id];
        let inherited = id != 0 && skip[parent];
        skip[id] = inherited || (matches!(tree.nodes[id], html::Node::Element { .. }) && is_unlikely(tree, id));
    }
    skip
}

fn link_density(tree: &Tree, id: usize, text_len: usize) -> f64 {
    if text_len == 0 {
        return 1.0;
    }
    let mut link = 0usize;
    for d in tree.descendants(id) {
        if tree.name(d) == "a" {
            link += tree.text(d).trim().chars().count();
        }
    }
    (link as f64 / text_len as f64).min(1.0)
}

/// The article's HTML (raw, not yet sanitized) and its title, when the page
/// has a clear main text of at least a few hundred characters.
///
/// Every readable paragraph (long enough, not a link, few links inside)
/// adds its length to all its ancestors; the article is the deepest element
/// that holds at least three quarters of the page's paragraph text. Sites
/// wrap each paragraph in divs of its own, so scoring only parents and
/// grandparents (classic Readability) picks a single paragraph there.
pub fn extract(page: &str) -> Option<(String, String)> {
    let tree = Tree::parse(page);
    let skip = skipped(&tree);
    let n = tree.nodes.len();
    let mut sum = vec![0usize; n];
    let mut depth = vec![0usize; n];
    for id in 1..n {
        depth[id] = depth[tree.parent[id]] + 1;
    }
    for (id, &skipped_node) in skip.iter().enumerate() {
        if skipped_node || !matches!(tree.name(id), "p" | "pre" | "blockquote" | "li") {
            continue;
        }
        // Inside a link: a teaser or a menu, not prose.
        let mut a = tree.parent[id];
        let mut in_link = false;
        while a != 0 {
            if tree.name(a) == "a" {
                in_link = true;
                break;
            }
            a = tree.parent[a];
        }
        if in_link {
            continue;
        }
        let text = tree.text(id);
        let len = text.trim().chars().count();
        let min = if tree.name(id) == "li" { 80 } else { 40 };
        if len < min || link_density(&tree, id, len) > 0.5 {
            continue;
        }
        let mut cur = id;
        loop {
            sum[cur] += len;
            if cur == 0 {
                break;
            }
            cur = tree.parent[cur];
        }
    }
    let total = sum[0];
    if total < 250 {
        return None;
    }
    let top = (0..n)
        .filter(|&i| !skip[i] && sum[i] * 4 >= total * 3 && !matches!(tree.name(i), "p" | "li" | "pre" | "blockquote"))
        .max_by_key(|&i| depth[i])?;
    let content = tree.html(top, &|x| skip[x]);
    if html::to_text(&content).chars().count() < 250 {
        return None;
    }
    let metas = html::meta_tags(page);
    let title = metas.get("og:title").cloned().unwrap_or_else(|| {
        tree.descendants(0).into_iter().find(|&i| tree.name(i) == "title").map(|i| html::inline_text(&tree.text(i))).unwrap_or_default()
    });
    Some((content, title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_article_body() {
        let para = "This is a long paragraph of the real article, with commas, clauses, and enough words to count as content. ";
        let page = format!(
            r#"<html><head><title>Page</title><meta property="og:title" content="The Story"></head><body>
            <nav><a href="/">Home</a> <a href="/a">A section with a long enough link text, really</a></nav>
            <div class="sidebar"><p>{para}</p></div>
            <div class="article-body"><p>{para}</p><p>{para}</p><p>{para}</p></div>
            <div class="comments"><p>{para}</p></div>
            <footer><p>{para}</p></footer></body></html>"#
        );
        let (content, title) = extract(&page).expect("article");
        assert_eq!(title, "The Story");
        assert_eq!(content.matches("real article").count(), 3, "{content}");
        assert!(!content.contains("Home"));
    }

    #[test]
    fn short_pages_give_nothing() {
        assert!(extract("<html><body><p>Too short to be an article.</p></body></html>").is_none());
    }
}
