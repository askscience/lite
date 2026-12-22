//! YouTube, keyless: the public search results page (`ytInitialData`, the
//! JSON YouTube embeds in its HTML) for search, and the `oembed` endpoint
//! for one video's title, channel and still. Ported from the YouTube
//! plugin's `youtube_client.rs`.
//!
//! Playback is YouTube's own embed player (`youtube.com/embed/<id>`): the
//! window loads it in an iframe, never a `<video>`. A stored YouTube row
//! keeps the embed URL in `remote_url` and the watch page in `page_url`;
//! [`crate::library::Item::json`] adds `kind: "youtube"` and `embed_url`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use lite_compat::errors::AppError;
use lite_compat::services::percent_encode;

use super::{clip, DVideo, Page, Query};

/// One search hit, as the scraper finds it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoResult {
    pub video_id: String,
    pub title: String,
    pub channel: String,
    /// As YouTube prints it (`"3:21"`, `"1:02:03"`), empty for a live stream.
    pub duration: String,
    pub thumbnail: Option<String>,
}

impl VideoResult {
    /// The item the window shows: what a card needs and how it plays.
    pub fn item(&self) -> Value {
        json!({
            "id": format!("youtube:{}", self.video_id),
            "source": "youtube",
            "kind": "youtube",
            "video_id": self.video_id,
            "title": self.title,
            "channel": self.channel,
            "author": self.channel,
            "duration": self.duration,
            "duration_s": duration_secs(&self.duration),
            "thumbnail": self.thumbnail(),
            "embed_url": embed_url(&self.video_id),
            "page_url": watch_url(&self.video_id),
        })
    }

    /// The hit's still, or YouTube's standard one for the id.
    pub fn thumbnail(&self) -> String {
        self.thumbnail
            .as_deref()
            .and_then(super::safe_https)
            .unwrap_or_else(|| default_thumbnail(&self.video_id))
    }

    pub fn dvideo(&self) -> DVideo {
        DVideo {
            id: format!("youtube:{}", self.video_id),
            source: "youtube".into(),
            source_id: self.video_id.clone(),
            title: clip(&self.title, 300),
            author: clip(&self.channel, 200),
            duration_s: duration_secs(&self.duration) as i64,
            artwork: self.thumbnail(),
            page_url: watch_url(&self.video_id),
            stream_url: embed_url(&self.video_id),
            ..Default::default()
        }
    }
}

pub fn items(list: &[VideoResult]) -> Vec<Value> {
    list.iter().map(VideoResult::item).collect()
}

/// YouTube ids are 11 characters of `[A-Za-z0-9_-]`; a little slack.
pub fn valid_id(id: &str) -> bool {
    (6..=20).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn embed_url(id: &str) -> String {
    format!("https://www.youtube.com/embed/{id}")
}

pub fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

pub fn default_thumbnail(id: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
}

/// `"3:21"` → 201, `"1:02:03"` → 3723, unknown → 0.
pub fn duration_secs(text: &str) -> u32 {
    if text.trim().is_empty() {
        return 0;
    }
    let mut secs: u32 = 0;
    for part in text.split(':') {
        match part.trim().parse::<u32>() {
            Ok(n) => secs = secs.saturating_mul(60).saturating_add(n),
            Err(_) => return 0,
        }
    }
    secs
}

const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
                  (KHTML, like Gecko) Chrome/126.0 Safari/537.36";

/// Search results are cached briefly: the home asks for one query per
/// topic, so without this every visit would hammer YouTube (and be slow).
/// Ten minutes keeps it quick without going stale.
const CACHE_TTL: Duration = Duration::from_secs(600);
const CACHE_CAP: usize = 512;

type SearchCache = Mutex<HashMap<String, (Instant, Vec<VideoResult>)>>;

fn cache() -> &'static SearchCache {
    static C: OnceLock<SearchCache> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// One client for every search: its pool keeps the TLS session to
/// youtube.com open (the home runs a search per topic). A browser's
/// User-Agent, or YouTube answers a consent page.
fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(UA)
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_default()
    })
}

/// Search YouTube: up to `limit` videos, cached for ten minutes.
pub async fn search(query: &str, limit: usize) -> Result<Vec<VideoResult>, AppError> {
    let query = query.trim();
    if query.is_empty() {
        return Err(AppError::BadRequest("q required".into()));
    }
    let key = format!("{limit}\u{1}{query}");
    if let Ok(c) = cache().lock() {
        if let Some((at, hits)) = c.get(&key) {
            if at.elapsed() < CACHE_TTL {
                return Ok(hits.clone());
            }
        }
    }

    let url = format!("https://www.youtube.com/results?search_query={}", percent_encode(query));
    let resp = http().get(url).send().await.map_err(AppError::Http)?;
    if !resp.status().is_success() {
        return Err(AppError::Internal(format!("YouTube returned {}", resp.status())));
    }
    let html = resp.text().await.map_err(AppError::Http)?;
    let mut out = parse_results(&html)
        .ok_or_else(|| AppError::NotFound("YouTube returned no search data, try a simpler query".into()))?;
    out.truncate(limit);
    if out.is_empty() {
        return Err(AppError::NotFound("No videos matched, try a different query".into()));
    }

    if let Ok(mut c) = cache().lock() {
        if c.len() >= CACHE_CAP {
            // Drop what expired; only a cache still full of fresh results
            // (hundreds of distinct searches in ten minutes) starts over.
            c.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
            if c.len() >= CACHE_CAP {
                c.clear();
            }
        }
        c.insert(key, (Instant::now(), out.clone()));
    }
    Ok(out)
}

/// The videos on a results page, deduplicated, in YouTube's order; `None`
/// when the page carries no `ytInitialData`.
pub fn parse_results(html: &str) -> Option<Vec<VideoResult>> {
    let json = extract_initial_data(html)?;
    let mut out = Vec::new();
    walk_for_videos(&json, &mut out);
    let mut seen = std::collections::HashSet::new();
    out.retain(|v| seen.insert(v.video_id.clone()));
    Some(out)
}

/// Find `ytInitialData = {…};` in the HTML and return the JSON object.
fn extract_initial_data(html: &str) -> Option<Value> {
    let marker = "ytInitialData";
    let start = html.find(marker)? + marker.len();
    let rest = &html[start..];
    let brace = rest.find('{')?;
    let slice = &rest[brace..];
    let end = find_json_end(slice)?;
    serde_json::from_str::<Value>(&slice[..=end]).ok()
}

fn find_json_end(s: &str) -> Option<usize> {
    let mut depth = 0;
    let mut in_string = false;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Walk the tree for `videoRenderer` nodes (wherever YouTube nests them).
fn walk_for_videos(v: &Value, out: &mut Vec<VideoResult>) {
    match v {
        Value::Array(items) => {
            for item in items {
                walk_for_videos(item, out);
            }
        }
        Value::Object(map) => {
            if let Some(Value::Object(vr)) = map.get("videoRenderer") {
                if let Some(r) = parse_video_renderer(vr) {
                    out.push(r);
                }
            }
            for (key, val) in map {
                if key != "videoRenderer" {
                    walk_for_videos(val, out);
                }
            }
        }
        _ => {}
    }
}

fn runs_text(v: &Value) -> String {
    v.get("runs")
        .and_then(|r| r.as_array())
        .map(|runs| runs.iter().filter_map(|r| r.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join(""))
        .unwrap_or_default()
}

fn parse_video_renderer(vr: &serde_json::Map<String, Value>) -> Option<VideoResult> {
    let video_id = vr.get("videoId")?.as_str()?.to_string();
    if !valid_id(&video_id) {
        return None;
    }
    let title = runs_text(vr.get("title")?);
    if title.is_empty() {
        return None;
    }
    let channel = runs_text(vr.get("ownerText").unwrap_or(&Value::Null));
    let duration = vr
        .get("lengthText")
        .and_then(|l| l.get("simpleText"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string();
    let thumbnail = vr
        .get("thumbnail")
        .and_then(|t| t.get("thumbnails"))
        .and_then(|t| t.as_array())
        .and_then(|a| a.last())
        .and_then(|t| t.get("url"))
        .and_then(|u| u.as_str())
        .map(String::from);
    Some(VideoResult { video_id, title, channel, duration, thumbnail })
}

/* ── Discover source: views and one video ─────────────────────── */

/// Browse views when the window lists YouTube like the other sources (no
/// user signals here: the personal home is `/api/videos/youtube/home`).
pub const VIEWS: &[&str] = &["trending", "music", "gaming", "news", "science", "documentary"];

fn view_query(view: &str) -> &'static str {
    match view {
        "music" => "music videos",
        "gaming" => "gaming",
        "news" => "news today",
        "science" => "science explained",
        "documentary" => "documentary",
        _ => "trending",
    }
}

pub async fn browse(q: &Query) -> Result<Page, AppError> {
    let words = q.query.trim();
    let view = q.view_or(VIEWS);
    let terms = if words.is_empty() { view_query(view) } else { words };
    let hits = search(terms, (q.offset() + q.limit()).min(40)).await?;
    Ok(Page {
        source: "youtube".into(),
        view: if words.is_empty() { view.into() } else { String::new() },
        videos: hits.iter().skip(q.offset()).map(VideoResult::dvideo).collect(),
        has_more: false,
    })
}

/// One video by id, through `oembed` (title, channel, still).
pub async fn detail(id: &str) -> Result<DVideo, AppError> {
    if !valid_id(id) {
        return Err(AppError::BadRequest("not a YouTube id".into()));
    }
    let url = format!("https://www.youtube.com/oembed?format=json&url={}", percent_encode(&watch_url(id)));
    let resp = http().get(url).send().await.map_err(AppError::Http)?;
    if !resp.status().is_success() {
        return Err(AppError::NotFound("this YouTube video is not available".into()));
    }
    let v: Value = resp.json().await.map_err(|e| AppError::Internal(format!("unreadable answer: {e}")))?;
    Ok(oembed_video(id, &v))
}

pub fn oembed_video(id: &str, v: &Value) -> DVideo {
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    VideoResult {
        video_id: id.to_string(),
        title: s("title"),
        channel: s("author_name"),
        duration: String::new(),
        thumbnail: Some(s("thumbnail_url")).filter(|t| !t.is_empty()),
    }
    .dvideo()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><script>var ytInitialData = {"contents":{"list":[
        {"videoRenderer":{"videoId":"dQw4w9WgXcQ","title":{"runs":[{"text":"Never "},{"text":"Gonna"}]},
          "ownerText":{"runs":[{"text":"Rick Astley"}]},"lengthText":{"simpleText":"3:33"},
          "thumbnail":{"thumbnails":[{"url":"https://i.ytimg.com/a.jpg"},{"url":"https://i.ytimg.com/b.jpg"}]}}},
        {"shelf":{"items":[{"videoRenderer":{"videoId":"abcdefghijk","title":{"runs":[{"text":"Brace } in \"title\""}]}}}]}},
        {"videoRenderer":{"videoId":"dQw4w9WgXcQ","title":{"runs":[{"text":"dup"}]}}},
        {"videoRenderer":{"videoId":"bad id!","title":{"runs":[{"text":"x"}]}}}
    ]}};</script></html>"#;

    #[test]
    fn results_page_parses() {
        let v = parse_results(PAGE).unwrap();
        assert_eq!(v.len(), 2, "{v:?}");
        assert_eq!(v[0].video_id, "dQw4w9WgXcQ");
        assert_eq!(v[0].title, "Never Gonna");
        assert_eq!(v[0].channel, "Rick Astley");
        assert_eq!(v[0].duration, "3:33");
        assert_eq!(v[0].thumbnail.as_deref(), Some("https://i.ytimg.com/b.jpg"));
        assert_eq!(v[1].title, "Brace } in \"title\"");
        assert!(parse_results("<html>nothing</html>").is_none());
    }

    #[test]
    fn items_carry_the_embed() {
        let v = parse_results(PAGE).unwrap();
        let it = v[1].item();
        assert_eq!(it["id"], "youtube:abcdefghijk");
        assert_eq!(it["kind"], "youtube");
        assert_eq!(it["embed_url"], "https://www.youtube.com/embed/abcdefghijk");
        assert_eq!(it["thumbnail"], "https://i.ytimg.com/vi/abcdefghijk/hqdefault.jpg");
        assert_eq!(v[0].item()["duration_s"], 213);
        let d = v[0].dvideo();
        assert_eq!(d.stream_url, "https://www.youtube.com/embed/dQw4w9WgXcQ");
        assert_eq!(d.duration_s, 213);
    }

    #[test]
    fn oembed_maps() {
        let d = oembed_video("dQw4w9WgXcQ", &json!({"title": "T", "author_name": "C", "thumbnail_url": "https://i.ytimg.com/vi/x/hq.jpg"}));
        assert_eq!((d.title.as_str(), d.author.as_str()), ("T", "C"));
        assert_eq!(d.artwork, "https://i.ytimg.com/vi/x/hq.jpg");
    }

    #[test]
    fn durations_and_ids() {
        assert_eq!(duration_secs("1:02:03"), 3723);
        assert_eq!(duration_secs("LIVE"), 0);
        assert!(valid_id("dQw4w9WgXcQ"));
        assert!(!valid_id("../etc/pwd"));
    }
}
