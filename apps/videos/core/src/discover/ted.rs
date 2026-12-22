//! TED talks from TED's own video podcast feeds (MP4 enclosures on
//! `download.ted.com`, licensed CC BY-NC-ND 4.0).
//!
//! TED's general feeds (`ted.com/talks/rss`, `TEDTalks_video`, `TedtalksHD`)
//! now all redirect to the audio-only TED Talks Daily, and no current TED
//! feed carries video. The topic feeds below still answer with MP4 talks
//! that play, but TED stopped adding to them in 2023 (TED-Ed in 2020): the
//! "latest" view is the newest of what they hold, not this week's talks.

use futures::StreamExt;

use lite_compat::errors::AppError;

use super::feed::{self, Episode, Feed};
use super::podcast::{get_feed, https};
use super::{safe_https, DVideo, Page, Query};

pub const LICENSE: &str = "CC BY-NC-ND 4.0";
pub const LICENSE_URL: &str = "https://creativecommons.org/licenses/by-nc-nd/4.0/";

/// `(view, feed)`; `latest` merges them all.
pub const FEEDS: &[(&str, &str)] = &[
    ("science", "https://feeds.feedburner.com/iTunesPodcastTTScienceMedicine"),
    ("society", "https://feeds.feedburner.com/iTunesPodcastTTSocietyCulture"),
    ("education", "https://feeds.feedburner.com/iTunesPodcastTTEducation"),
    ("arts", "https://feeds.feedburner.com/iTunesPodcastTTArts"),
    ("kids", "https://feeds.feedburner.com/iTunesPodcastTTKidsFamily"),
    ("music", "https://feeds.feedburner.com/iTunesPodcastTTMusic"),
    ("news", "https://feeds.feedburner.com/iTunesPodcastTTNewsPolitics"),
    ("teded", "https://feeds.feedburner.com/Ted-edPodcast"),
];

pub const VIEWS: &[&str] = &["latest", "science", "society", "education", "arts", "kids", "music", "news", "teded"];

/// A talk's id: TED's product number (`download.ted.com/products/126384.mp4`),
/// else a key of its guid.
pub fn talk_id(e: &Episode) -> String {
    let product = e
        .enclosure_url
        .split("/products/")
        .nth(1)
        .and_then(|rest| rest.split(['.', '?']).next())
        .filter(|n| !n.is_empty() && n.len() <= 12 && n.chars().all(|c| c.is_ascii_digit()));
    match product {
        Some(n) => n.to_string(),
        None => feed::key_of(&e.guid),
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 16 && id.chars().all(|c| c.is_ascii_hexdigit())
}

/// The page without TED's feed tracking (`?rss=...`).
fn clean_link(link: &str) -> String {
    let base = link.split('?').next().unwrap_or("");
    safe_https(&https(base)).unwrap_or_default()
}

/// Titles are "Talk title | Speaker".
pub fn talk_video(f: &Feed, e: &Episode) -> DVideo {
    let id = talk_id(e);
    let (title, speaker) = match e.title.rsplit_once(" | ") {
        Some((t, s)) => (t.trim().to_string(), s.trim().to_string()),
        None => (e.title.clone(), e.author.clone()),
    };
    let year = chrono::DateTime::from_timestamp(e.published, 0)
        .and_then(|d| d.format("%Y").to_string().parse().ok())
        .unwrap_or(0);
    DVideo {
        id: format!("ted:{id}"),
        source: "ted".into(),
        source_id: id,
        kind: "video".into(),
        title,
        author: if speaker.is_empty() { "TED".into() } else { speaker },
        attribution: "TED".into(),
        year: if e.published > 0 { year } else { 0 },
        published: e.published,
        duration_s: e.duration_s,
        artwork: safe_https(&https(&e.image)).unwrap_or_default(),
        description: e.description.clone(),
        license: LICENSE.into(),
        license_url: LICENSE_URL.into(),
        page_url: clean_link(&e.link),
        stream_url: safe_https(&e.enclosure_url).unwrap_or_default(),
        show: f.title.clone(),
        ..Default::default()
    }
}

fn feed_talks(f: &Feed) -> Vec<DVideo> {
    f.video_episodes().iter().map(|e| talk_video(f, e)).filter(|v| !v.stream_url.is_empty()).collect()
}

/// The talks of some feeds, newest first, one copy of each.
async fn talks(urls: Vec<String>) -> Vec<DVideo> {
    let lists: Vec<Vec<DVideo>> = futures::stream::iter(urls)
        .map(|u: String| async move { get_feed(&u).await.map(|f| feed_talks(&f)).unwrap_or_default() })
        .buffer_unordered(4)
        .collect()
        .await;
    let mut seen = std::collections::HashSet::new();
    let mut all: Vec<DVideo> = lists.into_iter().flatten().filter(|v| seen.insert(v.id.clone())).collect();
    all.sort_by_key(|x| std::cmp::Reverse(x.published));
    all
}

pub async fn browse(q: &Query) -> Result<Page, AppError> {
    let words: Vec<String> = q.query.split_whitespace().map(|w| w.to_lowercase()).collect();
    let view = q.view_or(VIEWS);
    let urls: Vec<String> = FEEDS
        .iter()
        .filter(|(v, _)| !words.is_empty() || view == "latest" || *v == view)
        .map(|(_, u)| u.to_string())
        .collect();
    let all: Vec<DVideo> = talks(urls)
        .await
        .into_iter()
        .filter(|v| {
            let hay = format!("{} {} {}", v.title, v.author, v.description).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .collect();
    if all.is_empty() && words.is_empty() {
        return Err(AppError::NotFound("TED's feeds did not answer".into()));
    }
    let total = all.len();
    Ok(Page {
        source: "ted".into(),
        view: if words.is_empty() { view.into() } else { String::new() },
        has_more: q.offset() + q.limit() < total,
        videos: all.into_iter().skip(q.offset()).take(q.limit()).collect(),
    })
}

pub async fn detail(id: &str) -> Result<DVideo, AppError> {
    talks(FEEDS.iter().map(|(_, u)| u.to_string()).collect())
        .await
        .into_iter()
        .find(|v| v.source_id == id)
        .ok_or_else(|| AppError::NotFound("this talk is no longer in TED's feeds".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd" xmlns:media="http://search.yahoo.com/mrss/" version="2.0"><channel>
  <title>TED Talks Science and Medicine</title><itunes:author>TED</itunes:author>
  <itunes:image href="http://images.ted.com/images/ted/podcast/en/sci.png"/>
  <item>
    <title>The wonderful world of life in a drop of water | Simone Bianco and Tom Zimmerman</title>
    <itunes:author>Simone Bianco and Tom Zimmerman</itunes:author>
    <description><![CDATA["Hold your breath," says inventor Tom Zimmerman.]]></description>
    <enclosure length="" type="video/mp4" url="https://download.ted.com/products/126384.mp4?apikey=172BB350-0011"/>
    <link>https://www.ted.com/talks/simone_bianco_and_tom_zimmerman_the_wonderful_world?rss=172BB350-0011</link>
    <guid isPermaLink="false">en.video.talk.ted.com:11684:86</guid>
    <pubDate>Wed, 07 Mar 2018 20:51:31 +0000</pubDate>
    <itunes:duration>00:10:56</itunes:duration>
    <media:thumbnail url="https://pi.tedcdn.com/r/x.jpg?w=480" width="480"/>
  </item>
</channel></rss>"#;

    #[test]
    fn talks_parse() {
        let f = feed::parse(TED).unwrap();
        let v = feed_talks(&f);
        assert_eq!(v.len(), 1);
        let t = &v[0];
        assert_eq!(t.id, "ted:126384");
        assert_eq!(t.title, "The wonderful world of life in a drop of water");
        assert_eq!(t.author, "Simone Bianco and Tom Zimmerman");
        assert_eq!(t.attribution, "TED");
        assert_eq!(t.license, "CC BY-NC-ND 4.0");
        assert_eq!(t.duration_s, 656);
        assert_eq!(t.year, 2018);
        assert_eq!(t.artwork, "https://pi.tedcdn.com/r/x.jpg?w=480");
        assert_eq!(t.page_url, "https://www.ted.com/talks/simone_bianco_and_tom_zimmerman_the_wonderful_world");
        assert!(t.stream_url.starts_with("https://download.ted.com/products/126384.mp4"));
        assert_eq!(super::super::parse_id(&t.id).map(|(s, _)| s), Some(super::super::Source::Ted));
    }

    #[test]
    fn views_match_feeds() {
        for (v, _) in FEEDS {
            assert!(VIEWS.contains(v));
        }
        assert_eq!(VIEWS[0], "latest");
        assert!(valid_id("126384"));
        assert!(!valid_id("../x"));
    }
}
