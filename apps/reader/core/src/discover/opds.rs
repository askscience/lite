//! OPDS 1.x (Atom) catalogues: navigation and acquisition feeds, and the
//! OpenSearch description a catalogue's search link points to.
//!
//! The parser is lenient: plain Atom feeds with `enclosure` links (Standard
//! Ebooks' public feeds) and the Project Gutenberg OPDS search (entries that
//! only link to a per-book feed) come out as entries too.

use roxmltree::{Document, Node, ParsingOptions};

const ACQ: &str = "http://opds-spec.org/acquisition";

/// A parsed feed.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Feed {
    pub title: String,
    /// Entries that link to books.
    pub books: Vec<Entry>,
    /// Entries that link to other feeds (navigation).
    pub navigation: Vec<NavLink>,
    /// `rel="next"`.
    pub next: Option<String>,
    /// `rel="search"`: an OpenSearch description, or an Atom template.
    pub search: Option<SearchLink>,
    /// `rel="start"`.
    pub start: Option<String>,
    /// `rel="up"`.
    pub up: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SearchLink {
    /// The URL of an OpenSearch description document.
    Description(String),
    /// A URL template with `{searchTerms}`.
    Template(String),
}

#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct NavLink {
    pub title: String,
    pub url: String,
    pub summary: String,
}

/// One acquisition link.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Acquisition {
    pub url: String,
    pub mime: String,
    pub length: Option<u64>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub language: String,
    pub summary: String,
    pub subjects: Vec<String>,
    pub published: String,
    /// The best download (EPUB first), if any.
    pub acquisition: Option<Acquisition>,
    pub cover: Option<String>,
    pub thumbnail: Option<String>,
    /// An alternate (HTML) page or a per-book feed (`subsection`).
    pub page: Option<String>,
    pub subsection: Option<String>,
}

fn join(base: &url::Url, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with("data:") {
        return None;
    }
    let u = base.join(href).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.to_string())
}

fn child<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

fn text_of(n: Option<Node<'_, '_>>) -> String {
    n.map(|n| crate::html::collapse(&n.descendants().filter(|d| d.is_text()).map(|d| d.text().unwrap_or("")).collect::<String>())).unwrap_or_default()
}

/// Atom text constructs: `type="html"` content is markup in text, `xhtml`
/// is child elements; both end up as plain text.
fn atom_text(n: Option<Node<'_, '_>>) -> String {
    let Some(n) = n else { return String::new() };
    let raw = text_of(Some(n));
    if n.attribute("type") == Some("html") || raw.contains('<') {
        crate::html::strip_tags(&raw)
    } else {
        raw
    }
}

/// How much a download type is wanted (higher first); `None` skips it.
pub fn mime_rank(mime: &str) -> Option<u8> {
    let m = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    Some(match m.as_str() {
        "application/epub+zip" => 9,
        "application/vnd.comicbook+zip" | "application/x-cbz" => 6,
        "text/plain" => 4,
        "text/markdown" => 3,
        "application/pdf" => 2,
        _ => return None,
    })
}

/// The file extension the Reader uses for a download type.
pub fn mime_ext(mime: &str) -> &'static str {
    let m = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match m.as_str() {
        "application/vnd.comicbook+zip" | "application/x-cbz" => "cbz",
        "text/plain" => "txt",
        "text/markdown" => "md",
        "application/pdf" => "pdf",
        _ => "epub",
    }
}

fn is_feed_type(t: &str) -> bool {
    t.contains("application/atom+xml") || t.contains("opds-catalog")
}

fn parse_doc(xml: &str) -> Result<Document<'_>, String> {
    Document::parse_with_options(xml, ParsingOptions { allow_dtd: true, ..Default::default() }).map_err(|e| format!("not a catalogue feed: {e}"))
}

/// Parse an OPDS / Atom feed fetched from `base`.
pub fn parse_feed(xml: &str, base: &url::Url) -> Result<Feed, String> {
    let doc = parse_doc(xml)?;
    let root = doc.root_element();
    if root.tag_name().name() != "feed" {
        return Err("not a catalogue feed (no Atom <feed>)".into());
    }
    let mut feed = Feed { title: text_of(child(root, "title")), ..Default::default() };
    for l in root.children().filter(|c| c.is_element() && c.tag_name().name() == "link") {
        let rel = l.attribute("rel").unwrap_or("");
        let ty = l.attribute("type").unwrap_or("");
        let Some(href) = l.attribute("href").and_then(|h| join(base, h)) else { continue };
        match rel {
            "next" => feed.next = Some(href),
            "start" => feed.start = Some(href),
            "up" => feed.up = Some(href),
            "search" => {
                let raw = l.attribute("href").unwrap_or("");
                if raw.contains("{searchTerms}") {
                    // Keep the braces: `join` would percent-encode them.
                    let t = base.join(raw).map(|u| u.to_string().replace("%7B", "{").replace("%7D", "}")).unwrap_or_default();
                    feed.search = Some(SearchLink::Template(t));
                } else if ty.contains("opensearchdescription") || feed.search.is_none() {
                    feed.search = Some(SearchLink::Description(href));
                }
            }
            _ => {}
        }
    }
    for e in root.children().filter(|c| c.is_element() && c.tag_name().name() == "entry") {
        let mut entry = Entry {
            id: text_of(child(e, "id")),
            title: text_of(child(e, "title")),
            summary: {
                let s = atom_text(child(e, "summary"));
                if s.is_empty() { atom_text(child(e, "content")) } else { s }
            },
            published: {
                let p = text_of(e.children().find(|c| c.is_element() && matches!(c.tag_name().name(), "issued" | "published")));
                p.chars().take(10).collect()
            },
            ..Default::default()
        };
        for c in e.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "author" => {
                    let n = text_of(child(c, "name"));
                    if !n.is_empty() {
                        entry.authors.push(n);
                    }
                }
                "language" => {
                    if entry.language.is_empty() {
                        entry.language = text_of(Some(c)).to_ascii_lowercase();
                    }
                }
                "category" => {
                    if let Some(l) = c.attribute("label").or(c.attribute("term")).filter(|s| !s.is_empty()) {
                        if entry.subjects.len() < 8 && !entry.subjects.iter().any(|s| s == l) {
                            entry.subjects.push(l.to_string());
                        }
                    }
                }
                "thumbnail" => {
                    // Media RSS (`media:thumbnail url=`), used by Standard Ebooks.
                    if let Some(u) = c.attribute("url").and_then(|h| join(base, h)) {
                        entry.thumbnail.get_or_insert(u);
                    }
                }
                _ => {}
            }
        }
        let mut best: Option<(u8, Acquisition)> = None;
        let mut feed_link: Option<String> = None;
        for l in e.children().filter(|c| c.is_element() && c.tag_name().name() == "link") {
            let rel = l.attribute("rel").unwrap_or("alternate");
            let ty = l.attribute("type").unwrap_or("");
            let Some(href) = l.attribute("href").and_then(|h| join(base, h)) else { continue };
            if rel == ACQ || rel == format!("{ACQ}/open-access") || rel == "enclosure" {
                if let Some(rank) = mime_rank(ty) {
                    if best.as_ref().map(|(r, _)| rank > *r).unwrap_or(true) {
                        let length = l.attribute("length").and_then(|s| s.parse().ok());
                        best = Some((rank, Acquisition { url: href, mime: ty.split(';').next().unwrap_or("").trim().to_string(), length }));
                    }
                }
            } else if rel.starts_with(ACQ) {
                // buy, borrow, subscribe, sample: not free downloads.
            } else if rel == "http://opds-spec.org/image" || rel == "http://opds-spec.org/cover" || rel == "x-stanza-cover-image" {
                entry.cover.get_or_insert(href);
            } else if rel == "http://opds-spec.org/image/thumbnail" || rel == "http://opds-spec.org/thumbnail" || rel == "x-stanza-cover-image-thumbnail" {
                entry.thumbnail.get_or_insert(href);
            } else if rel == "subsection" && is_feed_type(ty) {
                entry.subsection.get_or_insert(href.clone());
                feed_link.get_or_insert(href);
            } else if is_feed_type(ty) {
                feed_link.get_or_insert(href);
            } else if rel == "alternate" && ty.contains("html") {
                entry.page.get_or_insert(href);
            }
        }
        if entry.thumbnail.is_none() {
            entry.thumbnail = entry.cover.clone();
        }
        if entry.cover.is_none() {
            entry.cover = entry.thumbnail.clone();
        }
        entry.acquisition = best.map(|(_, a)| a);
        let looks_like_book = entry.acquisition.is_some() || !entry.authors.is_empty() || is_gutenberg_book(&entry);
        if entry.acquisition.is_none() && !looks_like_book {
            if let Some(url) = feed_link {
                feed.navigation.push(NavLink { title: entry.title.clone(), url, summary: entry.summary.chars().take(300).collect() });
            }
            continue;
        }
        feed.books.push(entry);
    }
    Ok(feed)
}

fn is_gutenberg_book(e: &Entry) -> bool {
    gutenberg_number(&e.id).is_some() || e.subsection.as_deref().and_then(gutenberg_number).is_some()
}

/// The book number in a Project Gutenberg URL (`/ebooks/1012`, `/ebooks/1012.opds`).
pub fn gutenberg_number(s: &str) -> Option<u64> {
    let u = url::Url::parse(s).ok()?;
    let host = u.host_str()?.to_ascii_lowercase();
    if host != "www.gutenberg.org" && host != "gutenberg.org" {
        return None;
    }
    let mut segs = u.path_segments()?;
    if segs.next()? != "ebooks" {
        return None;
    }
    let tail = segs.next()?;
    let num = tail.split('.').next()?;
    num.parse().ok()
}

/// The search template of an OpenSearch description: the Atom one first.
pub fn parse_opensearch(xml: &str, base: &url::Url) -> Result<String, String> {
    let doc = parse_doc(xml)?;
    let root = doc.root_element();
    if root.tag_name().name() != "OpenSearchDescription" {
        return Err("not an OpenSearch description".into());
    }
    let mut best: Option<(u8, String)> = None;
    for u in root.children().filter(|c| c.is_element() && c.tag_name().name() == "Url") {
        let ty = u.attribute("type").unwrap_or("");
        let Some(t) = u.attribute("template") else { continue };
        let rank = if ty.contains("atom+xml") && ty.contains("acquisition") {
            3
        } else if ty.contains("atom+xml") {
            2
        } else {
            continue;
        };
        if best.as_ref().map(|(r, _)| rank > *r).unwrap_or(true) {
            let joined = base.join(t).map(|u| u.to_string().replace("%7B", "{").replace("%7D", "}")).unwrap_or_else(|_| t.to_string());
            best = Some((rank, joined));
        }
    }
    best.map(|(_, t)| t).ok_or_else(|| "the catalogue has no Atom search".into())
}

/// Fill an OpenSearch template: `{searchTerms}` gets the query, `count`,
/// `startPage` and `startIndex` get the paging, other optional parameters
/// (`{x?}`) are emptied.
pub fn fill_template(template: &str, terms: &str, page: u32, per_page: u32) -> String {
    let enc = |s: &str| -> String {
        s.bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect()
    };
    let page = page.max(1);
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let name = &rest[start + 1..start + end];
        let key = name.trim_end_matches('?');
        let key = key.rsplit(':').next().unwrap_or(key);
        let value = match key {
            "searchTerms" => enc(terms),
            "count" => per_page.to_string(),
            "startPage" => page.to_string(),
            "startIndex" => ((page - 1) * per_page + 1).to_string(),
            _ if name.ends_with('?') => String::new(),
            _ => String::new(),
        };
        out.push_str(&value);
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> url::Url {
        url::Url::parse("http://192.168.1.10:8080/opds/").unwrap()
    }

    const NAV: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:dc="http://purl.org/dc/terms/" xmlns:opds="http://opds-spec.org/2010/catalog">
  <id>urn:calibre:root</id>
  <title>calibre Library</title>
  <link rel="start" type="application/atom+xml;profile=opds-catalog;kind=navigation" href="/opds"/>
  <link rel="search" type="application/opensearchdescription+xml" href="/opds/search"/>
  <entry>
    <title>By Author</title>
    <id>urn:calibre:authors</id>
    <content type="text">Books sorted by author</content>
    <link type="application/atom+xml;profile=opds-catalog;kind=navigation" href="/opds/navcatalog/4f72"/>
  </entry>
  <entry>
    <title>Newest</title>
    <id>urn:calibre:newest</id>
    <link rel="http://opds-spec.org/sort/new" type="application/atom+xml;profile=opds-catalog;kind=acquisition" href="newest?offset=0"/>
  </entry>
</feed>"#;

    const ACQ_FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:dc="http://purl.org/dc/terms/" xmlns:dcterms="http://purl.org/dc/terms/">
  <title>Newest</title>
  <link rel="next" type="application/atom+xml;profile=opds-catalog;kind=acquisition" href="newest?offset=25"/>
  <link rel="search" type="application/atom+xml" href="/opds/search/{searchTerms}"/>
  <entry>
    <title>I Malavoglia</title>
    <id>urn:uuid:1234</id>
    <author><name>Giovanni Verga</name></author>
    <dc:language>it</dc:language>
    <dcterms:issued>1881-01-01</dcterms:issued>
    <category term="Fiction" label="Fiction"/>
    <content type="xhtml"><div xmlns="http://www.w3.org/1999/xhtml"><p>The story of a family of fishermen.</p></div></content>
    <link rel="http://opds-spec.org/acquisition/buy" type="application/epub+zip" href="/buy/1"/>
    <link rel="http://opds-spec.org/acquisition" type="application/pdf" href="/get/pdf/1"/>
    <link rel="http://opds-spec.org/acquisition" type="application/epub+zip" length="1234" href="/get/epub/1"/>
    <link rel="http://opds-spec.org/image" type="image/jpeg" href="/get/cover/1"/>
    <link rel="http://opds-spec.org/image/thumbnail" type="image/jpeg" href="/get/thumb/1"/>
  </entry>
</feed>"#;

    #[test]
    fn navigation_feed() {
        let f = parse_feed(NAV, &base()).unwrap();
        assert_eq!(f.title, "calibre Library");
        assert!(f.books.is_empty());
        assert_eq!(f.navigation.len(), 2);
        assert_eq!(f.navigation[0].title, "By Author");
        assert_eq!(f.navigation[0].url, "http://192.168.1.10:8080/opds/navcatalog/4f72");
        assert_eq!(f.navigation[0].summary, "Books sorted by author");
        assert_eq!(f.navigation[1].url, "http://192.168.1.10:8080/opds/newest?offset=0");
        assert_eq!(f.search, Some(SearchLink::Description("http://192.168.1.10:8080/opds/search".into())));
        assert_eq!(f.start.as_deref(), Some("http://192.168.1.10:8080/opds"));
    }

    #[test]
    fn acquisition_feed() {
        let f = parse_feed(ACQ_FEED, &base()).unwrap();
        assert_eq!(f.books.len(), 1);
        let b = &f.books[0];
        assert_eq!(b.title, "I Malavoglia");
        assert_eq!(b.authors, vec!["Giovanni Verga"]);
        assert_eq!(b.language, "it");
        assert_eq!(b.published, "1881-01-01");
        assert_eq!(b.summary, "The story of a family of fishermen.");
        assert_eq!(b.subjects, vec!["Fiction"]);
        let a = b.acquisition.as_ref().unwrap();
        assert_eq!(a.url, "http://192.168.1.10:8080/get/epub/1");
        assert_eq!(a.mime, "application/epub+zip");
        assert_eq!(a.length, Some(1234));
        assert_eq!(b.cover.as_deref(), Some("http://192.168.1.10:8080/get/cover/1"));
        assert_eq!(b.thumbnail.as_deref(), Some("http://192.168.1.10:8080/get/thumb/1"));
        assert_eq!(f.next.as_deref(), Some("http://192.168.1.10:8080/opds/newest?offset=25"));
        assert_eq!(f.search, Some(SearchLink::Template("http://192.168.1.10:8080/opds/search/{searchTerms}".into())));
    }

    #[test]
    fn standard_ebooks_atom() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<?xml-stylesheet href="https://standardebooks.org/feeds/atom/style" type="text/xsl"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:media="http://search.yahoo.com/mrss/">
  <script xmlns="http://www.w3.org/1999/xhtml" src="https://standardebooks.org/scripts/x.js"/>
  <title>Standard Ebooks - Newest Ebooks</title>
  <entry>
    <id>https://standardebooks.org/ebooks/ann-radcliffe/the-italian</id>
    <title>The Italian</title>
    <author><name>Ann Radcliffe</name></author>
    <summary type="text">The union of two young lovers is threatened by a scheming monk.</summary>
    <content type="html">&lt;p&gt;Long text&lt;/p&gt;</content>
    <media:thumbnail height="525" url="https://standardebooks.org/ebooks/ann-radcliffe/the-italian/downloads/cover-thumbnail.jpg" width="350"/>
    <link href="https://standardebooks.org/ebooks/ann-radcliffe/the-italian" rel="alternate" type="application/xhtml+xml"/>
    <link href="https://standardebooks.org/ebooks/ann-radcliffe/the-italian/downloads/ann-radcliffe_the-italian.epub?source=feed" length="800704" rel="enclosure" type="application/epub+zip"/>
    <link href="https://standardebooks.org/ebooks/ann-radcliffe/the-italian/downloads/ann-radcliffe_the-italian_advanced.epub?source=feed" length="900116" rel="enclosure" type="application/epub+zip"/>
  </entry>
</feed>"#;
        let f = parse_feed(xml, &url::Url::parse("https://standardebooks.org/feeds/atom/new-releases").unwrap()).unwrap();
        let b = &f.books[0];
        assert_eq!(b.title, "The Italian");
        assert!(b.acquisition.as_ref().unwrap().url.ends_with("ann-radcliffe_the-italian.epub?source=feed"));
        assert!(b.thumbnail.as_ref().unwrap().ends_with("cover-thumbnail.jpg"));
        assert_eq!(b.summary, "The union of two young lovers is threatened by a scheming monk.");
    }

    #[test]
    fn gutenberg_opds_search_entries_are_books() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
<title>Books: malavoglia</title>
<entry>
<id>https://www.gutenberg.org/ebooks/54684.opds</id>
<title>The House by the Medlar-Tree</title>
<content type="text">Giovanni Verga</content>
<link type="application/atom+xml;profile=opds-catalog" rel="subsection" href="/ebooks/54684.opds"/>
<link type="image/png" rel="http://opds-spec.org/image/thumbnail" href="data:image/png;base64,iVBOR"/>
</entry>
</feed>"#;
        let f = parse_feed(xml, &url::Url::parse("https://www.gutenberg.org/ebooks/search.opds/?query=malavoglia").unwrap()).unwrap();
        assert_eq!(f.books.len(), 1);
        assert_eq!(f.books[0].subsection.as_deref(), Some("https://www.gutenberg.org/ebooks/54684.opds"));
        assert_eq!(f.books[0].thumbnail, None, "data: URIs are dropped");
        assert_eq!(gutenberg_number(&f.books[0].id), Some(54684));
        assert_eq!(gutenberg_number("https://evil.org/ebooks/1"), None);
    }

    #[test]
    fn opensearch_template() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<OpenSearchDescription xmlns="http://a9.com/-/spec/opensearch/1.1/">
  <ShortName>Library</ShortName>
  <Url type="text/html" template="https://lib.example.org/search?q={searchTerms}"/>
  <Url type="application/atom+xml" template="/opds/search?q={searchTerms}&amp;n={count?}"/>
  <Url type="application/atom+xml;profile=opds-catalog;kind=acquisition" template="/opds/acq?q={searchTerms}&amp;page={startPage?}&amp;lang={language?}"/>
</OpenSearchDescription>"#;
        let t = parse_opensearch(xml, &url::Url::parse("https://lib.example.org/opds").unwrap()).unwrap();
        assert_eq!(t, "https://lib.example.org/opds/acq?q={searchTerms}&page={startPage?}&lang={language?}");
        assert_eq!(fill_template(&t, "i malavoglia", 2, 25), "https://lib.example.org/opds/acq?q=i%20malavoglia&page=2&lang=");
        assert_eq!(fill_template("http://h/s/{searchTerms}?s={startIndex}&c={count}", "città", 3, 10), "http://h/s/citt%C3%A0?s=21&c=10");
        assert!(parse_opensearch("<feed/>", &base()).is_err());
    }

    #[test]
    fn not_a_feed() {
        assert!(parse_feed("<html><body>hi</body></html>", &base()).is_err());
        assert!(parse_feed("not xml", &base()).is_err());
    }
}
