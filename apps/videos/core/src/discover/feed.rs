//! A small RSS 2.0 reader for video podcasts (`podcast.rs`, `ted.rs`), on
//! `roxmltree` like the Feeds plugin's parser: the channel (title, author,
//! artwork, licence) and its episodes with their enclosures. Only what a
//! video player needs; Atom and JSON Feed carry no podcasts worth having.

use std::time::Duration;

use chrono::DateTime;

use lite_compat::errors::AppError;

use super::{clip, strip_html};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Episode {
    /// `<itunes:explicit>` says yes (hidden on a child's account).
    pub explicit: bool,
    pub guid: String,
    pub title: String,
    pub author: String,
    pub description: String,
    /// Unix seconds, 0 when the date is missing or unreadable.
    pub published: i64,
    pub duration_s: i64,
    pub image: String,
    /// The episode's web page.
    pub link: String,
    pub enclosure_url: String,
    pub enclosure_type: String,
    pub enclosure_length: i64,
}

impl Episode {
    /// A video file by MIME type or extension.
    pub fn is_video(&self) -> bool {
        is_video(&self.enclosure_type, &self.enclosure_url)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Feed {
    pub title: String,
    pub author: String,
    pub description: String,
    pub artwork: String,
    pub link: String,
    pub language: String,
    /// `creativeCommons:license` or `podcast:license`, a URL or a name.
    pub license: String,
    /// `podcast:medium` (`video`, `film`, `audio`, ...), lowercased.
    pub medium: String,
    /// The channel's `<itunes:explicit>` says yes.
    pub explicit: bool,
    pub episodes: Vec<Episode>,
}

/// `<itunes:explicit>`: `yes`, `true` or `explicit` (Apple's three spellings).
fn says_explicit(text: &str) -> bool {
    matches!(text.trim().to_ascii_lowercase().as_str(), "yes" | "true" | "explicit")
}

/// A child's account (family settings) sees no explicit episodes, and none
/// at all of a show marked explicit.
pub fn drop_explicit(feed: &mut Feed, child: bool) {
    if !child {
        return;
    }
    if feed.explicit {
        feed.episodes.clear();
    } else {
        feed.episodes.retain(|e| !e.explicit);
    }
}

impl Feed {
    /// A video podcast: it says so (`podcast:medium` video or film), or
    /// most of its episodes with an enclosure carry a video.
    pub fn is_video(&self) -> bool {
        if matches!(self.medium.as_str(), "video" | "film") {
            return true;
        }
        let with = self.episodes.iter().filter(|e| !e.enclosure_url.is_empty()).count();
        let video = self.episodes.iter().filter(|e| e.is_video()).count();
        with > 0 && video * 2 >= with
    }

    /// Only the video episodes, newest first.
    pub fn video_episodes(&self) -> Vec<Episode> {
        let medium_video = matches!(self.medium.as_str(), "video" | "film");
        let mut out: Vec<Episode> = self
            .episodes
            .iter()
            .filter(|e| !e.enclosure_url.is_empty() && (e.is_video() || (medium_video && !is_audio(&e.enclosure_type, &e.enclosure_url))))
            .cloned()
            .collect();
        out.sort_by_key(|x| std::cmp::Reverse(x.published));
        out
    }
}

pub fn is_video(mime: &str, url: &str) -> bool {
    let m = mime.trim().to_ascii_lowercase();
    if m.starts_with("video/") {
        return true;
    }
    if m.starts_with("audio/") {
        return false;
    }
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    [".mp4", ".m4v", ".mov", ".webm"].iter().any(|e| path.ends_with(e))
}

fn is_audio(mime: &str, url: &str) -> bool {
    let m = mime.trim().to_ascii_lowercase();
    if m.starts_with("audio/") {
        return true;
    }
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    [".mp3", ".m4a", ".aac", ".ogg", ".oga", ".opus", ".flac", ".wav"].iter().any(|e| path.ends_with(e))
}

/// A cheap look at the start of a feed, before parsing it all: does it say
/// it is video, or do most of its first enclosures look like video? `None`
/// when the text has no enclosure at all.
pub fn sniff_video(text: &str) -> Option<bool> {
    let lower = text.to_ascii_lowercase();
    if let Some(p) = lower.find("<podcast:medium>") {
        let rest = &lower[p + 16..];
        let medium = rest.split('<').next().unwrap_or("").trim();
        if medium == "video" || medium == "film" {
            return Some(true);
        }
    }
    let mut total = 0;
    let mut video = 0;
    for chunk in lower.split("<enclosure").skip(1).take(20) {
        let tag = chunk.split('>').next().unwrap_or("");
        let attr = |name: &str| {
            let key = format!("{name}=");
            tag.find(&key).and_then(|i| {
                let rest = &tag[i + key.len()..];
                let q = rest.chars().next()?;
                if q != '"' && q != '\'' {
                    return None;
                }
                rest[1..].split(q).next().map(str::to_string)
            })
        };
        total += 1;
        if is_video(&attr("type").unwrap_or_default(), &attr("url").unwrap_or_default()) {
            video += 1;
        }
    }
    (total > 0).then_some(video * 2 >= total)
}

/// Bare `&` and HTML-only entities break XML parsers; feeds have both.
fn fix_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.find(';').filter(|&e| e <= 10);
        match end.map(|e| &after[..e]) {
            Some(name) if matches!(name, "amp" | "lt" | "gt" | "quot" | "apos") || name.starts_with('#') => {
                out.push('&');
            }
            Some("nbsp") => {
                out.push_str("&#160;");
                rest = &after[5..];
                continue;
            }
            _ => out.push_str("&amp;"),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn is(n: &roxmltree::Node, name: &str) -> bool {
    n.is_element() && n.tag_name().name().eq_ignore_ascii_case(name)
}

fn ns_has(n: &roxmltree::Node, needle: &str) -> bool {
    n.tag_name().namespace().is_some_and(|ns| ns.to_ascii_lowercase().contains(needle))
}

fn text_of(n: roxmltree::Node) -> String {
    let mut out = String::new();
    for d in n.descendants() {
        if d.is_text() {
            out.push_str(d.text().unwrap_or(""));
        }
    }
    out.trim().to_string()
}

/// `"00:10:56"`, `"10:56"`, `"656"` → seconds.
pub fn parse_duration(s: &str) -> i64 {
    let s = s.trim();
    if s.is_empty() {
        return 0;
    }
    let mut total: i64 = 0;
    for part in s.split(':') {
        let n: f64 = match part.trim().parse() {
            Ok(n) => n,
            Err(_) => return 0,
        };
        total = total.saturating_mul(60).saturating_add(n as i64);
    }
    total.max(0)
}

/// RFC 2822 (RSS) or RFC 3339 (Dublin Core) → Unix seconds.
pub fn parse_date(s: &str) -> i64 {
    let s = s.trim();
    if s.is_empty() {
        return 0;
    }
    if let Ok(d) = DateTime::parse_from_rfc2822(s) {
        return d.timestamp();
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return d.timestamp();
    }
    // Named zones chrono does not know ("PST", "CEST"): read as UTC.
    if let Some((head, _zone)) = s.rsplit_once(' ') {
        if let Ok(d) = DateTime::parse_from_rfc2822(&format!("{head} +0000")) {
            return d.timestamp();
        }
    }
    0
}

/// Parse an RSS feed.
pub fn parse(text: &str) -> Result<Feed, String> {
    let fixed = fix_entities(text.trim_start_matches('\u{feff}').trim_start());
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(&fixed, opts).map_err(|e| format!("not a valid feed: {e}"))?;
    let root = doc.root_element();
    if !root.tag_name().name().eq_ignore_ascii_case("rss") {
        return Err("not an RSS feed".into());
    }
    let channel = root.children().find(|c| is(c, "channel")).ok_or("RSS feed without a channel")?;
    let mut feed = Feed::default();
    for c in channel.children().filter(|c| c.is_element()) {
        let name = c.tag_name().name();
        match name {
            "explicit" => feed.explicit = says_explicit(&text_of(c)),
            "title" if feed.title.is_empty() => feed.title = text_of(c),
            "link" if feed.link.is_empty() && !ns_has(&c, "atom") => feed.link = text_of(c),
            "description" if feed.description.is_empty() => feed.description = text_of(c),
            "summary" if feed.description.is_empty() => feed.description = text_of(c),
            "language" => feed.language = text_of(c),
            "author" if feed.author.is_empty() => feed.author = text_of(c),
            "image" => {
                if let Some(href) = c.attribute("href") {
                    feed.artwork = href.trim().to_string();
                } else if feed.artwork.is_empty() {
                    if let Some(u) = c.children().find(|x| is(x, "url")) {
                        feed.artwork = text_of(u);
                    }
                }
            }
            "license" => feed.license = text_of(c),
            "medium" => feed.medium = text_of(c).to_ascii_lowercase(),
            "item" => feed.episodes.push(parse_item(c)),
            _ => {}
        }
    }
    drop_explicit(&mut feed, lite_compat::services::is_family_child());
    feed.title = clip(&strip_html(&feed.title), 300);
    feed.author = clip(&strip_html(&feed.author), 200);
    feed.description = clip(&strip_html(&feed.description), 2000);
    Ok(feed)
}

fn parse_item(item: roxmltree::Node) -> Episode {
    let mut e = Episode::default();
    let mut date = String::new();
    let mut summary = String::new();
    let mut media_thumb = String::new();
    let mut itunes_title = String::new();
    for c in item.children().filter(|c| c.is_element()) {
        match c.tag_name().name() {
            "explicit" => e.explicit = says_explicit(&text_of(c)),
            "title" if ns_has(&c, "itunes") => itunes_title = text_of(c),
            "title" if e.title.is_empty() => e.title = text_of(c),
            "link" if e.link.is_empty() && !ns_has(&c, "atom") => e.link = text_of(c),
            "guid" => e.guid = text_of(c),
            "description" => e.description = text_of(c),
            "summary" | "subtitle" if summary.is_empty() => summary = text_of(c),
            "author" | "creator" if e.author.is_empty() => {
                let a = text_of(c);
                // RSS authors are "mail@example.com (Name)".
                e.author = match (a.find('('), a.rfind(')')) {
                    (Some(l), Some(r)) if r > l => a[l + 1..r].to_string(),
                    _ => a,
                };
            }
            "pubDate" => date = text_of(c),
            "date" if date.is_empty() => date = text_of(c),
            "duration" => e.duration_s = parse_duration(&text_of(c)),
            "image" => {
                if let Some(h) = c.attribute("href") {
                    e.image = h.trim().to_string();
                }
            }
            "thumbnail" if media_thumb.is_empty() => media_thumb = c.attribute("url").unwrap_or("").trim().to_string(),
            "enclosure" => {
                let url = c.attribute("url").unwrap_or("").trim().to_string();
                let mime = c.attribute("type").unwrap_or("").trim().to_string();
                // A video enclosure beats an earlier other one.
                if !url.is_empty() && (e.enclosure_url.is_empty() || (is_video(&mime, &url) && !e.is_video())) {
                    e.enclosure_length = c.attribute("length").and_then(|l| l.trim().parse().ok()).unwrap_or(0);
                    e.enclosure_url = url;
                    e.enclosure_type = mime;
                }
            }
            "content" if ns_has(&c, "search.yahoo.com/mrss") => {
                let url = c.attribute("url").unwrap_or("").trim();
                let mime = c.attribute("type").unwrap_or("");
                let medium = c.attribute("medium").unwrap_or("");
                if !url.is_empty() && e.enclosure_url.is_empty() && (is_video(mime, url) || medium == "video") {
                    e.enclosure_url = url.to_string();
                    e.enclosure_type = if mime.is_empty() { "video/mp4".into() } else { mime.to_string() };
                }
                if e.duration_s == 0 {
                    e.duration_s = c.attribute("duration").and_then(|d| d.parse().ok()).unwrap_or(0);
                }
            }
            _ => {}
        }
    }
    if e.title.is_empty() {
        e.title = itunes_title;
    }
    if e.description.is_empty() {
        e.description = summary;
    }
    if e.image.is_empty() {
        e.image = media_thumb;
    }
    if e.guid.is_empty() {
        e.guid = if e.enclosure_url.is_empty() { e.link.clone() } else { e.enclosure_url.clone() };
    }
    e.published = parse_date(&date);
    e.title = clip(&strip_html(&e.title), 300);
    e.author = clip(&strip_html(&e.author), 200);
    e.description = clip(&strip_html(&e.description), 4000);
    e
}

/// FNV-1a, for short stable ids out of URLs and guids.
pub fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn key_of(s: &str) -> String {
    format!("{:016x}", fnv(s.trim()))
}

/// A browser's User-Agent: some podcast hosts refuse anything else.
pub const BROWSER_UA: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

fn http() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(BROWSER_UA)
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            // Every hop stays on public hosts (a feed must not point the
            // plugin at the local network).
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 6 || !public_host(attempt.url().host_str().unwrap_or("")) {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .unwrap_or_default()
    })
}

/// Fetch a feed's text, at most `max` bytes (`truncated` when cut short).
/// Only `http(s)` URLs to public hosts.
pub async fn fetch(url: &str, max: usize) -> Result<(String, bool), AppError> {
    let parsed = url::Url::parse(url.trim()).map_err(|_| AppError::BadRequest("not a feed URL".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") || !public_host(parsed.host_str().unwrap_or("")) {
        return Err(AppError::BadRequest("not a feed URL".into()));
    }
    let mut resp = http().get(parsed).send().await.map_err(AppError::Http)?;
    if !resp.status().is_success() {
        return Err(AppError::NotFound(format!("the feed answered {}", resp.status())));
    }
    let mut body: Vec<u8> = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = resp.chunk().await.map_err(AppError::Http)? {
        body.extend_from_slice(&chunk);
        if body.len() >= max {
            body.truncate(max);
            truncated = true;
            break;
        }
    }
    Ok((String::from_utf8_lossy(&body).into_owned(), truncated))
}

/// Not a name for this machine or the local network.
pub fn public_host(host: &str) -> bool {
    let h = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    if h.is_empty() || h == "localhost" || h.ends_with(".localhost") || h.ends_with(".local") || h.ends_with(".internal") || !h.contains('.') {
        return false;
    }
    if let Ok(ip) = h.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => !(v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast()),
            std::net::IpAddr::V6(_) => false,
        };
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_sees_no_explicit_episodes() {
        let rss = |channel: &str| {
            format!(r#"<rss xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"><channel><title>S</title>{channel}
              <item><title>Clean</title><enclosure url="https://e.x/1.mp4" type="video/mp4"/></item>
              <item><title>Rude</title><itunes:explicit>yes</itunes:explicit><enclosure url="https://e.x/2.mp4" type="video/mp4"/></item>
            </channel></rss>"#)
        };
        let mut feed = parse(&rss("")).unwrap();
        assert_eq!(feed.episodes.len(), 2, "an adult sees everything");
        drop_explicit(&mut feed, true);
        assert_eq!(feed.episodes.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Clean"]);
        let mut feed = parse(&rss("<itunes:explicit>true</itunes:explicit>")).unwrap();
        assert!(feed.explicit);
        drop_explicit(&mut feed, true);
        assert!(feed.episodes.is_empty(), "a show marked explicit: nothing");
    }

    pub const TWIT: &str = r#"<?xml version="1.0" encoding="utf-8" ?>
<rss xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd" xmlns:media="http://search.yahoo.com/mrss/"
     xmlns:creativeCommons="http://backend.userland.com/creativeCommonsRssModule" version="2.0">
<channel>
  <title>This Week in Tech (Video)</title>
  <itunes:author>TWiT</itunes:author>
  <link>https://twit.tv/shows/this-week-in-tech</link>
  <description>Tech news &nbsp;& more</description>
  <creativeCommons:license>https://creativecommons.org/licenses/by-nc-nd/4.0/</creativeCommons:license>
  <itunes:image href="https://twit.tv/art.jpg"/>
  <item>
    <title>TWiT 1112: Older</title>
    <pubDate>Sun, 29 Nov 2026 15:50:56 PST</pubDate>
    <guid>twit1112</guid>
    <itunes:duration>2:41:07</itunes:duration>
    <enclosure url="https://cdn.twit.tv/video/twit1112.mp4" length="123" type="video/mp4"/>
  </item>
  <item>
    <title>TWiT 1113: Newer</title>
    <itunes:title>Newer</itunes:title>
    <pubDate>Sun, 06 Dec 2026 15:50:56 -0800</pubDate>
    <description><![CDATA[<p>NVIDIA &amp; friends</p>]]></description>
    <itunes:image href="https://twit.tv/1113.jpg"/>
    <enclosure url="https://cdn.twit.tv/video/twit1113.mp4" length="456" type="video/mp4"/>
  </item>
  <item><title>No media</title><link>https://twit.tv/x</link></item>
</channel></rss>"#;

    const AUDIO: &str = r#"<rss version="2.0"><channel><title>Talk</title>
      <item><title>a</title><enclosure url="https://x.org/a.mp3" type="audio/mpeg"/></item>
      <item><title>b</title><enclosure url="https://x.org/b.mp3" type="audio/mpeg"/></item>
      <item><title>c</title><enclosure url="https://x.org/c.mp4" type=""/></item>
    </channel></rss>"#;

    const MEDIUM: &str = r#"<rss version="2.0" xmlns:podcast="https://podcastindex.org/namespace/1.0"><channel>
      <title>Films</title><podcast:medium>film</podcast:medium>
      <item><title>a</title><enclosure url="https://x.org/stream?id=1" type="application/octet-stream"/></item>
    </channel></rss>"#;

    #[test]
    fn video_feed_parses() {
        let f = parse(TWIT).unwrap();
        assert_eq!(f.title, "This Week in Tech (Video)");
        assert_eq!(f.author, "TWiT");
        assert_eq!(f.artwork, "https://twit.tv/art.jpg");
        assert_eq!(f.license, "https://creativecommons.org/licenses/by-nc-nd/4.0/");
        assert!(f.description.starts_with("Tech news"));
        assert_eq!(f.episodes.len(), 3);
        assert!(f.is_video());
        let eps = f.video_episodes();
        assert_eq!(eps.len(), 2);
        assert_eq!(eps[0].title, "TWiT 1113: Newer", "newest first");
        assert_eq!(eps[0].description, "NVIDIA & friends");
        assert_eq!(eps[0].image, "https://twit.tv/1113.jpg");
        assert_eq!(eps[1].duration_s, 2 * 3600 + 41 * 60 + 7);
        assert!(eps[1].published > 0, "named zone read as UTC");
        assert_eq!(eps[0].guid, "https://cdn.twit.tv/video/twit1113.mp4");
    }

    #[test]
    fn audio_feed_is_not_video() {
        let f = parse(AUDIO).unwrap();
        assert!(!f.is_video());
        assert_eq!(f.video_episodes().len(), 1, "the one .mp4 episode");
        assert_eq!(sniff_video(AUDIO), Some(false));
        assert_eq!(sniff_video(TWIT), Some(true));
        assert_eq!(sniff_video("<rss><channel></channel></rss>"), None);
    }

    #[test]
    fn podcast_medium_counts() {
        let f = parse(MEDIUM).unwrap();
        assert_eq!(f.medium, "film");
        assert!(f.is_video());
        assert_eq!(f.video_episodes().len(), 1);
        assert_eq!(sniff_video(MEDIUM), Some(true));
    }

    #[test]
    fn helpers() {
        assert_eq!(parse_duration("00:10:56"), 656);
        assert_eq!(parse_duration("656"), 656);
        assert_eq!(parse_duration("abc"), 0);
        assert_eq!(parse_date("Wed, 07 Mar 2018 20:51:31 +0000"), 1520455891);
        assert_eq!(parse_date("2026-12-07T19:00:00Z"), 1796670000);
        assert!(is_video("", "https://a.org/x.M4V?x=1"));
        assert!(!is_video("audio/mp4", "https://a.org/x.mp4"));
        assert!(public_host("feeds.twit.tv"));
        assert!(!public_host("localhost"));
        assert!(!public_host("192.168.1.2"));
        assert!(!public_host("127.0.0.1"));
        assert!(!public_host("[::1]"));
        assert!(parse("<html></html>").is_err());
        assert_eq!(key_of("a"), key_of(" a "));
    }
}
