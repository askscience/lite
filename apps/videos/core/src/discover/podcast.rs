//! Video podcasts, keyless: Apple's iTunes Search API finds shows (and
//! their feed URLs), each feed is read with `feed.rs` and only video
//! episodes are kept. An episode plays from its enclosure, straight from
//! the podcast's host.
//!
//! Ids: a show is the FNV key of its feed URL (`feed::key_of`), an episode
//! `podcast:<feed key>/<guid key>`. Resolving an episode needs its feed's
//! URL: the feeds seen are kept in memory and in `videos_podcast_feeds`
//! (migration `002`), so an id still resolves after a restart.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures::StreamExt;
use serde::Serialize;
use serde_json::Value as Json;

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::services::percent_encode;
use lite_compat::util::as_text;

use super::feed::{self, Episode, Feed};
use super::{clip, license_name, safe_https, safe_link, DVideo, Page, Query};

/// Well-known video podcasts that publish today (checked 2026-12-08: each
/// returned `video/mp4` enclosures dated this month).
pub const STARTERS: &[(&str, &str)] = &[
    ("This Week in Tech (Video)", "https://feeds.twit.tv/twit_video_hd.xml"),
    ("Security Now (Video)", "https://feeds.twit.tv/sn_video_hd.xml"),
    ("Windows Weekly (Video)", "https://feeds.twit.tv/ww_video_hd.xml"),
    ("MacBreak Weekly (Video)", "https://feeds.twit.tv/mbw_video_hd.xml"),
    ("Untitled Linux Show (Video)", "https://feeds.twit.tv/uls_video_hd.xml"),
    ("Tech News Weekly (Video)", "https://feeds.twit.tv/tnw_video_hd.xml"),
    ("Democracy Now! Video", "https://www.democracynow.org/podcast-video.xml"),
    ("tagesschau", "https://www.tagesschau.de/multimedia/sendung/tagesschau_20_uhr/podcast-ts2000-video-100~podcast.xml"),
    ("c't uplink (HD-Video)", "https://www.heise.de/ct/uplink/ctuplinkvideohd.rss"),
    ("UCTV Science (Video)", "https://podcast.uctv.tv/uctv_video_science.rss"),
    ("DW Video-Thema", "https://rss.dw.com/xml/DKpodcast_videothema_de"),
];

pub const VIEWS: &[&str] = &["latest"];

/// Largest feed read (TED Talks Daily runs to 10 MB).
const FEED_MAX: usize = 12 * 1024 * 1024;
/// What a search reads of each candidate feed to tell video from audio.
const SNIFF_MAX: usize = 192 * 1024;
const FEED_TTL: Duration = Duration::from_secs(30 * 60);
const SNIFF_TTL: Duration = Duration::from_secs(12 * 3600);

/// A show: a search result, a starter or a subscription.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Show {
    /// The feed key.
    pub id: String,
    pub feed_url: String,
    pub title: String,
    pub author: String,
    pub artwork: String,
    pub description: String,
    pub genre: String,
    pub page_url: String,
    pub license: String,
    /// Unix seconds of the newest video episode, 0 unknown.
    pub latest_at: i64,
    pub episode_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<DVideo>,
}

/* ── caches ───────────────────────────────────────────────────── */

type FeedCache = Mutex<HashMap<String, (Instant, Arc<Feed>)>>;

fn feeds() -> &'static FeedCache {
    static F: OnceLock<FeedCache> = OnceLock::new();
    F.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sniffs() -> &'static Mutex<HashMap<String, (Instant, bool)>> {
    static S: OnceLock<Mutex<HashMap<String, (Instant, bool)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Feed key → URL, for every feed seen.
fn urls() -> &'static Mutex<HashMap<String, String>> {
    static U: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    U.get_or_init(|| {
        let map = STARTERS.iter().map(|(_, u)| (feed::key_of(u), u.to_string())).collect();
        Mutex::new(map)
    })
}

pub fn register(url: &str) -> String {
    let key = feed::key_of(url);
    if let Ok(mut u) = urls().lock() {
        if u.len() > 5000 {
            u.clear();
        }
        u.insert(key.clone(), url.trim().to_string());
    }
    key
}

pub fn url_of(key: &str) -> Option<String> {
    urls().lock().ok()?.get(key).cloned()
}

/// The feed's URL from the table, into memory (after a restart).
pub fn url_from_db(db: &Db, key: &str) -> Option<String> {
    if let Some(u) = url_of(key) {
        return Some(u);
    }
    let rows = db.query("SELECT url FROM videos_podcast_feeds WHERE feed_key = ?1", &[Value::text(key)]).ok()?;
    let url = as_text(rows.first()?.first()?);
    register(&url);
    Some(url)
}

/// Remember a feed in the table (shared by every user: it only maps a key
/// to a public URL and a title).
pub fn save_feed(db: &Db, show: &Show) {
    let _ = db.execute(
        "INSERT INTO videos_podcast_feeds (feed_key, url, title, artwork, updated_at) VALUES (?1, ?2, ?3, ?4, datetime('now')) \
         ON CONFLICT(feed_key) DO UPDATE SET url = excluded.url, title = excluded.title, artwork = excluded.artwork, \
         updated_at = excluded.updated_at",
        &[Value::text(&show.id), Value::text(&show.feed_url), Value::text(&show.title), Value::text(&show.artwork)],
    );
}

/* ── feeds ────────────────────────────────────────────────────── */

/// A feed, parsed, from the half-hour cache or the network.
pub async fn get_feed(url: &str) -> Result<Arc<Feed>, AppError> {
    let key = register(url);
    if let Ok(c) = feeds().lock() {
        if let Some((at, f)) = c.get(&key) {
            if at.elapsed() < FEED_TTL {
                return Ok(f.clone());
            }
        }
    }
    let (text, truncated) = feed::fetch(url, FEED_MAX).await?;
    if truncated {
        return Err(AppError::BadRequest(if feed::sniff_video(&text) == Some(false) {
            "this podcast has no video episodes".into()
        } else {
            "this feed is too large".into()
        }));
    }
    let parsed = Arc::new(feed::parse(&text).map_err(AppError::BadRequest)?);
    if let Ok(mut c) = feeds().lock() {
        if c.len() >= 200 {
            c.retain(|_, (at, _)| at.elapsed() < FEED_TTL);
            if c.len() >= 200 {
                c.clear();
            }
        }
        c.insert(key, (Instant::now(), parsed.clone()));
    }
    Ok(parsed)
}

/// `http://` art and media on hosts that serve both: the window only loads
/// `https://`.
pub fn https(url: &str) -> String {
    let u = url.trim();
    match u.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => u.to_string(),
    }
}

/// A licence the feed states: a Creative Commons URL gets its short name.
fn licence(raw: &str) -> (String, String) {
    let raw = raw.trim();
    if raw.is_empty() {
        return (String::new(), String::new());
    }
    match license_name(raw) {
        Some(name) => (name, safe_link(raw).unwrap_or_default()),
        None if raw.starts_with("http") => (String::new(), String::new()),
        None => (clip(raw, 60), String::new()),
    }
}

/// One episode as a Discover video.
pub fn episode_video(feed_key: &str, f: &Feed, e: &Episode) -> DVideo {
    let sid = format!("{feed_key}/{}", feed::key_of(&e.guid));
    let (license, license_url) = licence(&f.license);
    let year = chrono::DateTime::from_timestamp(e.published, 0)
        .map(|d| d.format("%Y").to_string().parse().unwrap_or(0))
        .unwrap_or(0);
    DVideo {
        id: format!("podcast:{sid}"),
        source: "podcast".into(),
        source_id: sid,
        kind: "video".into(),
        title: e.title.clone(),
        author: [&e.author, &f.author, &f.title].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default(),
        year: if e.published > 0 { year } else { 0 },
        published: e.published,
        duration_s: e.duration_s,
        artwork: safe_https(&https(if e.image.is_empty() { &f.artwork } else { &e.image })).unwrap_or_default(),
        description: e.description.clone(),
        license,
        license_url,
        page_url: safe_link(&e.link).or_else(|| safe_link(&f.link)).unwrap_or_default(),
        stream_url: safe_https(&https(&e.enclosure_url)).unwrap_or_default(),
        show: f.title.clone(),
        ..Default::default()
    }
}

/// A feed as a show, with up to `episodes` of its newest video episodes.
pub fn show_of(url: &str, f: &Feed, episodes: usize) -> Show {
    let key = feed::key_of(url);
    let eps = f.video_episodes();
    let (license, _) = licence(&f.license);
    Show {
        id: key.clone(),
        feed_url: url.trim().to_string(),
        title: f.title.clone(),
        author: f.author.clone(),
        artwork: safe_https(&https(&f.artwork)).unwrap_or_default(),
        description: f.description.clone(),
        page_url: safe_link(&f.link).unwrap_or_default(),
        license,
        latest_at: eps.first().map(|e| e.published).unwrap_or(0),
        episode_count: eps.len(),
        episodes: eps.iter().take(episodes).map(|e| episode_video(&key, f, e)).filter(|v| !v.stream_url.is_empty()).collect(),
        ..Default::default()
    }
}

/// A feed by URL as a video show, or an error when it carries no video.
pub async fn open(url: &str, episodes: usize) -> Result<Show, AppError> {
    let f = get_feed(url).await?;
    if !f.is_video() && f.video_episodes().is_empty() {
        return Err(AppError::BadRequest("this podcast has no video episodes".into()));
    }
    let show = show_of(url, &f, episodes);
    super::remember(&show.episodes);
    Ok(show)
}

/// Several feeds at once (four at a time); the ones that fail are left out.
pub async fn open_many(urls: Vec<String>, episodes: usize) -> Vec<Show> {
    let mut got: Vec<(usize, Show)> = futures::stream::iter(urls.into_iter().enumerate())
        .map(|(i, u)| async move { open(&u, episodes).await.ok().map(|s| (i, s)) })
        .buffer_unordered(4)
        .filter_map(|x| async move { x })
        .collect()
        .await;
    got.sort_by_key(|(i, _)| *i);
    got.into_iter().map(|(_, s)| s).collect()
}

/* ── search (iTunes) ──────────────────────────────────────────── */

pub fn itunes_url(term: &str, limit: usize) -> String {
    format!(
        "https://itunes.apple.com/search?media=podcast&entity=podcast&limit={}&term={}",
        limit.clamp(1, 50),
        percent_encode(term.trim())
    )
}

/// The shows in an iTunes Search answer (those with a feed URL; on a
/// child's account not the ones Apple marks explicit).
pub fn parse_itunes(v: &Json) -> Vec<Show> {
    parse_itunes_for(v, lite_compat::services::is_family_child())
}

pub fn parse_itunes_for(v: &Json, child: bool) -> Vec<Show> {
    v.get("results")
        .and_then(|r| r.as_array())
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let s = |k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
            let url = s("feedUrl");
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return None;
            }
            if child && (s("collectionExplicitness") == "explicit" || s("contentAdvisoryRating").eq_ignore_ascii_case("explicit")) {
                return None;
            }
            let art = [s("artworkUrl600"), s("artworkUrl100")].into_iter().find(|a| !a.is_empty()).unwrap_or_default();
            Some(Show {
                id: feed::key_of(&url),
                title: clip(&s("collectionName"), 300),
                author: clip(&s("artistName"), 200),
                artwork: safe_https(&art).unwrap_or_default(),
                genre: s("primaryGenreName"),
                page_url: safe_https(&s("collectionViewUrl")).unwrap_or_default(),
                latest_at: chrono::DateTime::parse_from_rfc3339(&s("releaseDate")).map(|d| d.timestamp()).unwrap_or(0),
                episode_count: r.get("trackCount").and_then(|n| n.as_u64()).unwrap_or(0) as usize,
                feed_url: url,
                ..Default::default()
            })
        })
        .collect()
}

/// Is this feed a video podcast? Reads its start once and remembers.
async fn sniff(url: &str) -> bool {
    if let Ok(s) = sniffs().lock() {
        if let Some((at, yes)) = s.get(url) {
            if at.elapsed() < SNIFF_TTL {
                return *yes;
            }
        }
    }
    let yes = match feed::fetch(url, SNIFF_MAX).await {
        Ok((text, _)) => feed::sniff_video(&text).unwrap_or(false),
        Err(_) => return false,
    };
    if let Ok(mut s) = sniffs().lock() {
        if s.len() > 5000 {
            s.clear();
        }
        s.insert(url.to_string(), (Instant::now(), yes));
    }
    yes
}

/// Video podcasts for a search: iTunes finds shows, then each feed's start
/// tells whether it carries video (eight feeds at a time).
pub async fn search(term: &str, limit: usize) -> Result<Vec<Show>, AppError> {
    let term = term.trim();
    if term.is_empty() {
        return Err(AppError::BadRequest("q required".into()));
    }
    // Most podcasts are audio only: ask for the term and for "<term> video"
    // (shows that say so in their name), the term's own hits first.
    let (plain_url, video_url) = (itunes_url(term, 40), itunes_url(&format!("{term} video"), 40));
    let (plain, video) = futures::join!(super::get_json(&plain_url), super::get_json(&video_url));
    if let (Err(e), Err(_)) = (&plain, &video) {
        return Err(AppError::Internal(e.to_string()));
    }
    let mut seen = std::collections::HashSet::new();
    let shows: Vec<Show> = [plain, video]
        .iter()
        .filter_map(|r| r.as_ref().ok())
        .flat_map(parse_itunes)
        .filter(|s| seen.insert(s.id.clone()))
        .collect();
    let mut kept: Vec<(usize, Show)> = futures::stream::iter(shows.into_iter().enumerate())
        .map(|(i, s)| async move { sniff(&s.feed_url).await.then_some((i, s)) })
        .buffer_unordered(8)
        .filter_map(|x| async move { x })
        .collect()
        .await;
    kept.sort_by_key(|(i, _)| *i);
    let out: Vec<Show> = kept.into_iter().map(|(_, s)| s).take(limit.clamp(1, 50)).collect();
    for s in &out {
        register(&s.feed_url);
    }
    Ok(out)
}

/* ── Discover source ──────────────────────────────────────────── */

/// The newest episodes across the starter shows (or those matching `q`).
pub async fn browse(q: &Query) -> Result<Page, AppError> {
    let shows = open_many(STARTERS.iter().map(|(_, u)| u.to_string()).collect(), 8).await;
    let words: Vec<String> = q.query.split_whitespace().map(|w| w.to_lowercase()).collect();
    let mut all: Vec<DVideo> = shows
        .into_iter()
        .flat_map(|s| s.episodes)
        .filter(|v| {
            let hay = format!("{} {} {}", v.title, v.show, v.author).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .collect();
    all.sort_by_key(|x| std::cmp::Reverse(x.published));
    let total = all.len();
    Ok(Page {
        source: "podcast".into(),
        view: if words.is_empty() { "latest".into() } else { String::new() },
        has_more: q.offset() + q.limit() < total,
        videos: all.into_iter().skip(q.offset()).take(q.limit()).collect(),
    })
}

/// `<feed key>/<guid key>`.
pub fn split_id(sid: &str) -> Option<(&str, &str)> {
    let (f, g) = sid.split_once('/')?;
    let hex = |s: &str| s.len() == 16 && s.chars().all(|c| c.is_ascii_hexdigit());
    (hex(f) && hex(g)).then_some((f, g))
}

/// One episode: its feed again (cached), the guid found.
pub async fn detail(sid: &str) -> Result<DVideo, AppError> {
    let (fkey, gkey) = split_id(sid).ok_or_else(|| AppError::BadRequest("unknown episode".into()))?;
    let url = url_of(fkey).ok_or_else(|| AppError::NotFound("open the podcast again".into()))?;
    let f = get_feed(&url).await?;
    f.episodes
        .iter()
        .find(|e| feed::key_of(&e.guid) == gkey)
        .map(|e| episode_video(fkey, &f, e))
        .ok_or_else(|| AppError::NotFound("this episode is no longer in the feed".into()))
}

/* ── subscriptions (`videos_podcast_subs`) ───────────────────── */

pub fn ensure_schema(db: &Db) {
    for sql in [
        "CREATE TABLE IF NOT EXISTS videos_podcast_subs (user_id TEXT NOT NULL, feed_key TEXT NOT NULL, url TEXT NOT NULL, \
         title TEXT NOT NULL DEFAULT '', author TEXT NOT NULL DEFAULT '', artwork TEXT NOT NULL DEFAULT '', \
         added_at TEXT NOT NULL DEFAULT (datetime('now')), PRIMARY KEY (user_id, feed_key))",
        "CREATE TABLE IF NOT EXISTS videos_podcast_feeds (feed_key TEXT PRIMARY KEY, url TEXT NOT NULL, \
         title TEXT NOT NULL DEFAULT '', artwork TEXT NOT NULL DEFAULT '', updated_at TEXT NOT NULL DEFAULT (datetime('now')))",
    ] {
        let _ = db.execute(sql, &[]);
    }
}

/// Subscriptions at most per user.
pub const SUBS_MAX: usize = 200;

pub fn subscribe(db: &Db, uid: &str, show: &Show) -> Result<(), AppError> {
    ensure_schema(db);
    let count = db.query("SELECT COUNT(*) FROM videos_podcast_subs WHERE user_id = ?1", &[Value::text(uid)])?;
    if count.first().map(|r| lite_compat::util::as_int(&r[0])).unwrap_or(0) as usize >= SUBS_MAX {
        return Err(AppError::BadRequest("too many subscriptions".into()));
    }
    db.execute(
        "INSERT INTO videos_podcast_subs (user_id, feed_key, url, title, author, artwork) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(user_id, feed_key) DO UPDATE SET url = excluded.url, title = excluded.title, \
         author = excluded.author, artwork = excluded.artwork",
        &[
            Value::text(uid),
            Value::text(&show.id),
            Value::text(&show.feed_url),
            Value::text(&show.title),
            Value::text(&show.author),
            Value::text(&show.artwork),
        ],
    )?;
    save_feed(db, show);
    Ok(())
}

pub fn unsubscribe(db: &Db, uid: &str, key: &str) -> Result<bool, AppError> {
    ensure_schema(db);
    Ok(db.execute("DELETE FROM videos_podcast_subs WHERE user_id = ?1 AND feed_key = ?2", &[Value::text(uid), Value::text(key)])? > 0)
}

/// The user's subscriptions as stored (no network, no episodes).
pub fn subscriptions(db: &Db, uid: &str) -> Result<Vec<Show>, AppError> {
    ensure_schema(db);
    let rows = db.query(
        "SELECT feed_key, url, title, author, artwork FROM videos_podcast_subs WHERE user_id = ?1 ORDER BY added_at DESC",
        &[Value::text(uid)],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            let url = as_text(&r[1]);
            register(&url);
            Show {
                id: as_text(&r[0]),
                feed_url: url,
                title: as_text(&r[2]),
                author: as_text(&r[3]),
                artwork: as_text(&r[4]),
                ..Default::default()
            }
        })
        .collect())
}

pub fn is_subscribed(db: &Db, uid: &str, key: &str) -> bool {
    ensure_schema(db);
    db.query("SELECT 1 FROM videos_podcast_subs WHERE user_id = ?1 AND feed_key = ?2", &[Value::text(uid), Value::text(key)])
        .map(|r| !r.is_empty())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_child_gets_no_explicit_shows() {
        let v = json!({"results": [
            {"collectionName": "Calm", "feedUrl": "https://a.x/feed", "collectionExplicitness": "notExplicit"},
            {"collectionName": "Rude", "feedUrl": "https://b.x/feed", "collectionExplicitness": "explicit"},
        ]});
        assert_eq!(parse_itunes_for(&v, false).len(), 2);
        let kept = parse_itunes_for(&v, true);
        assert_eq!(kept.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Calm"]);
    }

    const TWIT: &str = r#"<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"
      xmlns:creativeCommons="http://backend.userland.com/creativeCommonsRssModule"><channel>
      <title>This Week in Tech (Video)</title><itunes:author>TWiT</itunes:author>
      <link>https://twit.tv/shows/this-week-in-tech</link>
      <creativeCommons:license>https://creativecommons.org/licenses/by-nc-nd/4.0/</creativeCommons:license>
      <itunes:image href="http://twit.tv/art.jpg"/>
      <item><title>TWiT 1113</title><guid>twit1113</guid><link>https://twit.tv/1113</link>
        <pubDate>Sun, 06 Dec 2026 15:50:56 -0800</pubDate><itunes:duration>2:00:00</itunes:duration>
        <enclosure url="https://cdn.twit.tv/twit1113.mp4" type="video/mp4"/></item>
      <item><title>Audio extra</title><guid>a1</guid><enclosure url="https://cdn.twit.tv/a1.mp3" type="audio/mpeg"/></item>
    </channel></rss>"#;

    #[test]
    fn episodes_become_videos() {
        let f = feed::parse(TWIT).unwrap();
        let s = show_of("https://feeds.twit.tv/twit_video_hd.xml", &f, 5);
        assert_eq!(s.id, feed::key_of("https://feeds.twit.tv/twit_video_hd.xml"));
        assert_eq!(s.episode_count, 1);
        assert_eq!(s.artwork, "https://twit.tv/art.jpg", "upgraded to https");
        assert_eq!(s.license, "CC BY-NC-ND 4.0");
        let v = &s.episodes[0];
        assert!(v.id.starts_with("podcast:"));
        assert!(split_id(&v.source_id).is_some());
        assert_eq!(super::super::parse_id(&v.id).map(|(src, _)| src), Some(super::super::Source::Podcast));
        assert_eq!(v.stream_url, "https://cdn.twit.tv/twit1113.mp4");
        assert_eq!(v.kind, "video");
        assert_eq!(v.year, 2026);
        assert_eq!(v.duration_s, 7200);
        assert_eq!(v.author, "TWiT");
        assert_eq!(v.show, "This Week in Tech (Video)");
        assert_eq!(v.license_url, "https://creativecommons.org/licenses/by-nc-nd/4.0/");
        assert!(v.published > 0);
    }

    #[test]
    fn itunes_answer_parses() {
        let v = json!({"resultCount": 2, "results": [
            {"collectionName": "Security Now (Video)", "artistName": "TWiT", "feedUrl": "https://feeds.twit.tv/sn_video_hd.xml",
             "artworkUrl600": "https://is1.mzstatic.com/a.jpg", "primaryGenreName": "Technology", "trackCount": 21,
             "releaseDate": "2026-12-01T20:00:00Z", "collectionViewUrl": "https://podcasts.apple.com/x"},
            {"collectionName": "No feed"}
        ]});
        let shows = parse_itunes(&v);
        assert_eq!(shows.len(), 1);
        assert_eq!(shows[0].title, "Security Now (Video)");
        assert_eq!(shows[0].episode_count, 21);
        assert_eq!(shows[0].artwork, "https://is1.mzstatic.com/a.jpg");
        assert!(shows[0].latest_at > 0);
        assert!(itunes_url("ted talks", 10).ends_with("limit=10&term=ted%20talks"));
    }

    #[test]
    fn starters_are_registered() {
        let (_, url) = STARTERS[0];
        assert_eq!(url_of(&feed::key_of(url)).as_deref(), Some(url));
        assert!(split_id("0123456789abcdef/0123456789abcdef").is_some());
        assert!(split_id("0123/abc").is_none());
    }

    #[test]
    fn subscriptions_round_trip() {
        let db = Db::open(":memory:").unwrap();
        ensure_schema(&db);
        let show = Show { id: "0123456789abcdef".into(), feed_url: "https://x.org/feed".into(), title: "X".into(), ..Default::default() };
        subscribe(&db, "u1", &show).unwrap();
        subscribe(&db, "u1", &show).unwrap();
        assert!(is_subscribed(&db, "u1", &show.id));
        assert!(!is_subscribed(&db, "u2", &show.id));
        let subs = subscriptions(&db, "u1").unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].feed_url, "https://x.org/feed");
        assert_eq!(url_from_db(&db, &show.id).as_deref(), Some("https://x.org/feed"));
        assert!(unsubscribe(&db, "u1", &show.id).unwrap());
        assert!(subscriptions(&db, "u1").unwrap().is_empty());
    }
}
