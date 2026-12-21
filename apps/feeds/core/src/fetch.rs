//! Network access: feeds (with `ETag` / `Last-Modified`), article pages,
//! images for the proxy, and the subscribe flow with autodiscovery.

use std::sync::OnceLock;
use std::time::Duration;

use reqwest::header::{ACCEPT, CONTENT_TYPE, ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED, RETRY_AFTER};
use reqwest::StatusCode;

use crate::discover::{self, Candidate};
use crate::parse::{self, ParsedFeed};

/// A generic client name; no user details leave the machine.
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) Lite-Feeds/0.1";
pub const MAX_FEED: usize = 15 * 1024 * 1024;
pub const MAX_PAGE: usize = 6 * 1024 * 1024;
pub const MAX_IMAGE: usize = 12 * 1024 * 1024;

pub fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(25))
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::limited(8))
            .build()
            .unwrap_or_default()
    })
}

/// Only http(s), and never a loopback or private address typed by hand
/// (the image proxy must not become a door into the local network).
pub fn check_url(raw: &str) -> Result<url::Url, String> {
    let mut s = raw.trim().to_string();
    if s.starts_with("feed://") {
        s = format!("https://{}", &s[7..]);
    } else if !s.contains("://") {
        s = format!("https://{s}");
    }
    let u = url::Url::parse(&s).map_err(|_| format!("not a valid address: {raw}"))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err("only http and https addresses are supported".into());
    }
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    if host.is_empty() {
        return Err(format!("not a valid address: {raw}"));
    }
    Ok(u)
}

pub fn is_private_host(u: &url::Url) -> bool {
    match u.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified() || (ip.segments()[0] & 0xfe00) == 0xfc00,
        Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local"),
        None => true,
    }
}

async fn read_capped(resp: reqwest::Response, max: usize) -> Result<Vec<u8>, String> {
    use futures::StreamExt;
    if resp.content_length().is_some_and(|l| l as usize > max) {
        return Err("the document is too large".into());
    }
    let mut out = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if out.len() + chunk.len() > max {
            return Err("the document is too large".into());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// What a conditional feed fetch returned.
pub enum FeedFetch {
    NotModified,
    Ok { feed: Box<ParsedFeed>, etag: String, last_modified: String, final_url: String },
}

pub struct FetchError {
    pub message: String,
    pub retry_after: Option<i64>,
}

impl From<String> for FetchError {
    fn from(message: String) -> Self {
        FetchError { message, retry_after: None }
    }
}

/// Fetch and parse a feed, sending the validators from the last fetch.
pub async fn fetch_feed(url: &str, etag: &str, last_modified: &str) -> Result<FeedFetch, FetchError> {
    let mut req = client()
        .get(url)
        .header(ACCEPT, "application/rss+xml, application/atom+xml, application/feed+json, application/xml;q=0.9, text/xml;q=0.9, */*;q=0.5");
    if !etag.is_empty() {
        req = req.header(IF_NONE_MATCH, etag);
    }
    if !last_modified.is_empty() {
        req = req.header(IF_MODIFIED_SINCE, last_modified);
    }
    let resp = req.send().await.map_err(|e| FetchError::from(describe(&e)))?;
    let status = resp.status();
    if status == StatusCode::NOT_MODIFIED {
        return Ok(FeedFetch::NotModified);
    }
    if !status.is_success() {
        let retry_after = resp.headers().get(RETRY_AFTER).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<i64>().ok());
        return Err(FetchError { message: format!("the server answered {status}"), retry_after });
    }
    let header = |h| resp.headers().get(h).and_then(|v: &reqwest::header::HeaderValue| v.to_str().ok()).unwrap_or("").to_string();
    let etag = header(ETAG);
    let last_modified = header(LAST_MODIFIED);
    let content_type = header(CONTENT_TYPE);
    let final_url = resp.url().to_string();
    let bytes = read_capped(resp, MAX_FEED).await?;
    let text = parse::decode(&bytes, Some(&content_type));
    let feed = parse::parse(&text, &final_url).map_err(FetchError::from)?;
    Ok(FeedFetch::Ok { feed: Box::new(feed), etag, last_modified, final_url })
}

fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "the server did not answer in time".into()
    } else if e.is_connect() {
        "could not connect to the server".into()
    } else {
        let s = e.to_string();
        s.chars().take(200).collect()
    }
}

/// A web page as text, with its final URL.
pub async fn fetch_page(url: &str) -> Result<(String, String, String), String> {
    let resp = client()
        .get(url)
        .header(ACCEPT, "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
        .send()
        .await
        .map_err(|e| describe(&e))?;
    if !resp.status().is_success() {
        return Err(format!("the server answered {}", resp.status()));
    }
    let content_type = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let final_url = resp.url().to_string();
    let bytes = read_capped(resp, MAX_PAGE).await?;
    Ok((parse::decode(&bytes, Some(&content_type)), final_url, content_type))
}

/// An image for the proxy: (bytes, content type).
pub async fn fetch_image(url: &str) -> Result<(Vec<u8>, String), String> {
    let u = check_url(url)?;
    if is_private_host(&u) {
        return Err("private addresses are not proxied".into());
    }
    let resp = client().get(u).header(ACCEPT, "image/avif,image/webp,image/*;q=0.9").send().await.map_err(|e| describe(&e))?;
    if !resp.status().is_success() {
        return Err(format!("the server answered {}", resp.status()));
    }
    let ct = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    if !ct.starts_with("image/") || ct.contains("svg") {
        return Err("not an image".into());
    }
    Ok((read_capped(resp, MAX_IMAGE).await?, ct))
}

/// The result of looking at an address the user typed.
pub enum Found {
    /// The address is a feed.
    Feed { url: String, feed: Box<ParsedFeed>, etag: String, last_modified: String },
    /// A page advertising these feeds.
    Choices(Vec<Candidate>),
}

/// Look at an address: a feed is returned parsed; a page yields the feeds it
/// advertises, or the first common feed path that answers.
pub async fn discover(raw: &str) -> Result<Found, String> {
    let u = check_url(raw)?;
    let (text, final_url, _ct) = fetch_page(u.as_str()).await?;
    if parse::looks_like_feed(&text) {
        let feed = parse::parse(&text, &final_url)?;
        return Ok(Found::Feed { url: final_url, feed: Box::new(feed), etag: String::new(), last_modified: String::new() });
    }
    let mut found = discover::candidates(&text, &final_url);
    if found.is_empty() {
        let base = url::Url::parse(&final_url).map_err(|e| e.to_string())?;
        for path in discover::COMMON_PATHS {
            let Ok(try_url) = base.join(path) else { continue };
            if let Ok(FeedFetch::Ok { feed, final_url, .. }) = fetch_feed(try_url.as_str(), "", "").await {
                found.push(Candidate { url: final_url, title: feed.title });
                break;
            }
        }
    }
    if found.is_empty() {
        return Err("no feed found at this address".into());
    }
    Ok(Found::Choices(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_normalised_and_checked() {
        assert_eq!(check_url("example.com/rss").unwrap().as_str(), "https://example.com/rss");
        assert_eq!(check_url("feed://example.com/rss").unwrap().as_str(), "https://example.com/rss");
        assert!(check_url("javascript:alert(1)").is_err());
        assert!(check_url("file:///etc/passwd").is_err());
        assert!(is_private_host(&check_url("http://127.0.0.1/x").unwrap()));
        assert!(is_private_host(&check_url("http://192.168.1.2/x").unwrap()));
        assert!(is_private_host(&check_url("http://localhost:8080/x").unwrap()));
        assert!(!is_private_host(&check_url("https://example.com/x").unwrap()));
    }

    /// Network check of the starter feeds and of discovery (not run by
    /// default: `cargo test -p shiny-feeds-plugin -- --ignored`).
    #[tokio::test]
    #[ignore]
    async fn live_starters_parse() {
        let mut failures = Vec::new();
        for lang in ["it", "en", "de", "fr", "es"] {
            for s in crate::suggest::starters(lang).into_iter().filter(|s| s["lang"] == lang) {
                let url = s["url"].as_str().unwrap().to_string();
                match fetch_feed(&url, "", "").await {
                    Ok(FeedFetch::Ok { feed, .. }) => {
                        println!("{lang} {} -> {} items, podcast={}", feed.title, feed.items.len(), feed.is_podcast());
                        if feed.items.is_empty() {
                            failures.push(format!("{url}: no items"));
                        }
                    }
                    Ok(FeedFetch::NotModified) => {}
                    Err(e) => failures.push(format!("{url}: {}", e.message)),
                }
            }
        }
        match discover("https://www.ilpost.it/").await {
            Ok(Found::Choices(c)) => println!("discovered {:?}", c),
            Ok(Found::Feed { url, .. }) => println!("feed {url}"),
            Err(e) => failures.push(format!("discover: {e}")),
        }
        // Full-text extraction on a real article.
        if let Ok(FeedFetch::Ok { feed, .. }) = fetch_feed("https://feeds.bbci.co.uk/news/rss.xml", "", "").await {
            let url = feed.items.iter().find(|i| i.url.contains("/articles/")).map(|i| i.url.clone()).unwrap_or_default();
            let (page, _, _) = fetch_page(&url).await.unwrap();
            match crate::extract::extract(&page) {
                Some((html, title)) => println!("extracted {title}: {} chars", crate::html::to_text(&html).len()),
                None => failures.push(format!("extract {url}")),
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }
}
