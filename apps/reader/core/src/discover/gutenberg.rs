//! Project Gutenberg: Gutendex (a JSON index of the catalogue) first, and
//! Project Gutenberg's own OPDS search when Gutendex does not answer (it is a
//! volunteer service and often overloaded).
//!
//! Gutenberg's rules for robots: no bulk crawling, a clear User-Agent, one
//! book at a time on a person's request. Searches are cached for ten
//! minutes ([`super::cache`]); downloads only happen when the user (or the
//! assistant on their behalf) asks for a book.

use serde::Deserialize;

use super::opds::{self, Feed};
use super::Item;

pub const GUTENDEX: &str = "https://gutendex.com/books/";
pub const PG_OPDS_SEARCH: &str = "https://www.gutenberg.org/ebooks/search.opds/";
/// Gutendex pages hold 32 books; PG's OPDS 25.
pub const GUTENDEX_PAGE: u32 = 32;
pub const PG_PAGE: u32 = 25;

/// Ready-made lists: id and the Gutendex `topic` (subjects and bookshelves).
pub const LISTS: &[(&str, &str)] = &[
    ("popular", ""),
    ("fiction", "fiction"),
    ("poetry", "poetry"),
    ("children", "children"),
    ("adventure", "adventure"),
    ("mystery", "detective"),
    ("scifi", "science fiction"),
    ("drama", "drama"),
    ("philosophy", "philosophy"),
    ("history", "history"),
];

pub fn topic_of(list: &str) -> Option<&'static str> {
    LISTS.iter().find(|(id, _)| *id == list).map(|(_, t)| *t)
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// A Gutendex query URL. `lang` empty means every language.
pub fn gutendex_url(query: &str, lang: &str, topic: &str, page: u32) -> String {
    let mut params = vec![];
    if !query.trim().is_empty() {
        params.push(format!("search={}", enc(query.trim())));
    }
    if !lang.is_empty() {
        params.push(format!("languages={}", enc(lang)));
    }
    if !topic.is_empty() {
        params.push(format!("topic={}", enc(topic)));
    }
    params.push("sort=popular".into());
    if page > 1 {
        params.push(format!("page={page}"));
    }
    format!("{GUTENDEX}?{}", params.join("&"))
}

/// The same request as PG OPDS search (`l.<lang>` and `s.<subject>` are
/// Gutenberg's own query prefixes).
pub fn pg_opds_url(query: &str, lang: &str, topic: &str, page: u32) -> String {
    let mut q: Vec<String> = Vec::new();
    if !query.trim().is_empty() {
        q.push(query.trim().to_string());
    }
    if !lang.is_empty() {
        q.push(format!("l.{lang}"));
    }
    for w in topic.split_whitespace() {
        q.push(format!("s.{w}"));
    }
    let mut url = format!("{PG_OPDS_SEARCH}?query={}&sort_order=downloads", enc(&q.join(" ")));
    if page > 1 {
        url.push_str(&format!("&start_index={}", (page - 1) * PG_PAGE + 1));
    }
    url
}

/// The EPUB (with pictures) of book `n`.
pub fn epub_url(n: u64) -> String {
    format!("https://www.gutenberg.org/ebooks/{n}.epub3.images")
}

pub fn cover_url(n: u64) -> String {
    format!("https://www.gutenberg.org/cache/epub/{n}/pg{n}.cover.medium.jpg")
}

pub fn page_url(n: u64) -> String {
    format!("https://www.gutenberg.org/ebooks/{n}")
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct Page {
    pub count: u64,
    pub next: Option<String>,
    pub results: Vec<Book>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct Book {
    pub id: u64,
    pub title: String,
    pub authors: Vec<Person>,
    pub summaries: Vec<String>,
    pub subjects: Vec<String>,
    pub bookshelves: Vec<String>,
    pub languages: Vec<String>,
    pub copyright: Option<bool>,
    pub media_type: String,
    pub formats: std::collections::HashMap<String, String>,
    pub download_count: u64,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct Person {
    pub name: String,
    pub birth_year: Option<i64>,
    pub death_year: Option<i64>,
}

/// "Verga, Giovanni" reads "Giovanni Verga".
pub fn natural_name(name: &str) -> String {
    match name.split_once(", ") {
        Some((last, first)) if !first.contains(',') && !first.is_empty() => format!("{first} {last}"),
        _ => name.to_string(),
    }
}

/// The best EPUB link in a Gutendex `formats` map: the one with pictures.
pub fn best_epub(formats: &std::collections::HashMap<String, String>) -> Option<String> {
    let mut epubs: Vec<&String> = formats.iter().filter(|(k, _)| k.starts_with("application/epub+zip")).map(|(_, v)| v).collect();
    // `.epub3.images` / `.epub.images` first, `.epub.noimages` last.
    epubs.sort_by_key(|u| if u.contains("noimages") { (2, u.len()) } else if u.contains("images") { (0, u.len()) } else { (1, u.len()) });
    epubs.first().map(|s| s.to_string())
}

/// Parse a Gutendex page into items. Books still under copyright and
/// non-text media are skipped.
pub fn parse_gutendex(json: &[u8]) -> Result<(Vec<Item>, u64, bool), String> {
    let page: Page = serde_json::from_slice(json).map_err(|e| format!("Gutendex answered something unexpected: {e}"))?;
    let items = page
        .results
        .into_iter()
        .filter(|b| b.copyright != Some(true) && (b.media_type.is_empty() || b.media_type == "Text"))
        .filter_map(|b| {
            let download = best_epub(&b.formats)?;
            let summary = b.summaries.first().map(|s| s.replace(" (This is an automatically generated summary.)", "")).unwrap_or_default();
            let mut subjects: Vec<String> = b
                .bookshelves
                .iter()
                .map(|s| s.trim_start_matches("Category: ").to_string())
                .chain(b.subjects.iter().map(|s| s.split(" -- ").next().unwrap_or(s).to_string()))
                .collect();
            subjects.dedup();
            subjects.truncate(6);
            Some(Item {
                id: format!("gutenberg:{}", b.id),
                source: "gutenberg".into(),
                title: b.title.trim().to_string(),
                authors: b.authors.iter().map(|a| natural_name(&a.name)).collect(),
                language: b.languages.first().cloned().unwrap_or_default(),
                summary,
                subjects,
                cover: b.formats.get("image/jpeg").cloned().or_else(|| Some(cover_url(b.id))),
                download: Some(download),
                mime: "application/epub+zip".into(),
                page: Some(page_url(b.id)),
                downloads: Some(b.download_count),
                ..Default::default()
            })
        })
        .collect();
    Ok((items, page.count, page.next.is_some()))
}

/// Items from PG's own OPDS search: each entry only links to its per-book
/// feed, but the book number gives the EPUB and cover addresses. When the
/// search was filtered by language, the titles carry " (Language)".
pub fn items_from_pg_feed(feed: &Feed, lang: &str) -> Vec<Item> {
    feed.books
        .iter()
        .filter_map(|e| {
            let n = opds::gutenberg_number(&e.id).or_else(|| e.subsection.as_deref().and_then(opds::gutenberg_number))?;
            let mut title = e.title.clone();
            if let Some(i) = title.rfind(" (") {
                if title.ends_with(')') && !lang.is_empty() {
                    title.truncate(i);
                }
            }
            let authors = if e.authors.is_empty() && !e.summary.is_empty() { vec![e.summary.clone()] } else { e.authors.clone() };
            Some(Item {
                id: format!("gutenberg:{n}"),
                source: "gutenberg".into(),
                title,
                authors,
                language: lang.to_string(),
                cover: Some(cover_url(n)),
                download: Some(epub_url(n)),
                mime: "application/epub+zip".into(),
                page: Some(page_url(n)),
                ..Default::default()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"count":1119,"next":"https://gutendex.com/books/?languages=it&page=2&sort=popular","previous":null,"results":[
      {"id":1012,"title":"La Divina Commedia di Dante","authors":[{"name":"Dante Alighieri","birth_year":1265,"death_year":1321}],
       "summaries":["\"La Divina Commedia\" is a poem. (This is an automatically generated summary.)"],"editors":[],"translators":[],
       "subjects":["Epic poetry, Italian -- Translations into English"],"bookshelves":["Category: Poetry"],"languages":["it"],"copyright":false,
       "media_type":"Text","formats":{"application/epub+zip":"https://www.gutenberg.org/ebooks/1012.epub.noimages",
       "application/x-mobipocket-ebook":"https://www.gutenberg.org/ebooks/1012.kf8.images",
       "image/jpeg":"https://www.gutenberg.org/cache/epub/1012/pg1012.cover.medium.jpg"},"download_count":5000},
      {"id":2,"title":"Under copyright","authors":[],"summaries":[],"subjects":[],"bookshelves":[],"languages":["en"],"copyright":true,
       "media_type":"Text","formats":{"application/epub+zip":"https://www.gutenberg.org/ebooks/2.epub3.images"},"download_count":1},
      {"id":3,"title":"A recording","authors":[],"languages":["en"],"copyright":false,"media_type":"Sound",
       "formats":{"application/epub+zip":"https://www.gutenberg.org/ebooks/3.epub3.images"}},
      {"id":61885,"title":" Ricordi d'infanzia ","authors":[{"name":"De Amicis, Edmondo"}],"languages":["it"],"copyright":false,"media_type":"Text",
       "formats":{"application/epub+zip":"https://www.gutenberg.org/ebooks/61885.epub3.images","text/html":"x"},"download_count":9700}
    ]}"#;

    #[test]
    fn gutendex_json() {
        let (items, count, more) = parse_gutendex(SAMPLE.as_bytes()).unwrap();
        assert_eq!(count, 1119);
        assert!(more);
        assert_eq!(items.len(), 2, "copyrighted and non-text entries are skipped");
        let d = &items[0];
        assert_eq!(d.id, "gutenberg:1012");
        assert_eq!(d.authors, vec!["Dante Alighieri"]);
        assert_eq!(d.language, "it");
        assert_eq!(d.summary, "\"La Divina Commedia\" is a poem.");
        assert_eq!(d.download.as_deref(), Some("https://www.gutenberg.org/ebooks/1012.epub.noimages"));
        assert_eq!(d.cover.as_deref(), Some("https://www.gutenberg.org/cache/epub/1012/pg1012.cover.medium.jpg"));
        assert_eq!(d.subjects[0], "Poetry");
        assert_eq!(d.downloads, Some(5000));
        let r = &items[1];
        assert_eq!(r.title, "Ricordi d'infanzia");
        assert_eq!(r.authors, vec!["Edmondo De Amicis"]);
        assert_eq!(r.cover.as_deref(), Some("https://www.gutenberg.org/cache/epub/61885/pg61885.cover.medium.jpg"));
        assert!(parse_gutendex(b"<html>503</html>").is_err());
    }

    #[test]
    fn prefers_epub_with_images() {
        let mut f = std::collections::HashMap::new();
        f.insert("application/epub+zip".to_string(), "https://www.gutenberg.org/ebooks/5.epub.noimages".to_string());
        f.insert("application/epub+zip; charset=x".to_string(), "https://www.gutenberg.org/ebooks/5.epub3.images".to_string());
        assert_eq!(best_epub(&f).as_deref(), Some("https://www.gutenberg.org/ebooks/5.epub3.images"));
    }

    #[test]
    fn urls() {
        assert_eq!(gutendex_url("i malavoglia", "it", "", 1), "https://gutendex.com/books/?search=i%20malavoglia&languages=it&sort=popular");
        assert_eq!(gutendex_url("", "en", "science fiction", 3), "https://gutendex.com/books/?languages=en&topic=science%20fiction&sort=popular&page=3");
        assert_eq!(pg_opds_url("", "it", "poetry", 2), "https://www.gutenberg.org/ebooks/search.opds/?query=l.it%20s.poetry&sort_order=downloads&start_index=26");
        assert_eq!(natural_name("Verga, Giovanni"), "Giovanni Verga");
        assert_eq!(natural_name("Dante Alighieri"), "Dante Alighieri");
        assert_eq!(topic_of("mystery"), Some("detective"));
        assert_eq!(topic_of("nope"), None);
    }

    #[test]
    fn pg_feed_items() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Books</title>
<entry><id>https://www.gutenberg.org/ebooks/1012.opds</id><title>La Divina Commedia di Dante (Italian)</title><content type="text">Dante Alighieri</content>
<link type="application/atom+xml;profile=opds-catalog" rel="subsection" href="/ebooks/1012.opds"/></entry></feed>"#;
        let feed = opds::parse_feed(xml, &url::Url::parse(PG_OPDS_SEARCH).unwrap()).unwrap();
        let items = items_from_pg_feed(&feed, "it");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "La Divina Commedia di Dante");
        assert_eq!(items[0].authors, vec!["Dante Alighieri"]);
        assert_eq!(items[0].download.as_deref(), Some("https://www.gutenberg.org/ebooks/1012.epub3.images"));
    }
}
