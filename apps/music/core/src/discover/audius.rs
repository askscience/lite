//! Audius (https://audius.co): tracks artists publish for anyone to stream.
//!
//! The public API needs no key. `https://api.audius.co` answers with the
//! API hosts to use (`{ "data": ["https://..."] }`); every request names the
//! app (`app_name`) and nothing about the user. Streams are
//! `/v1/tracks/{id}/stream`, which redirects to a content node; the window's
//! `<audio>` follows it. Audius tracks are not offered for download here:
//! most are "All rights reserved", free to stream but not to keep.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value as Json;

use lite_compat::errors::AppError;
use lite_compat::services::percent_encode;

use super::{get_json, DCollection, DTrack, Page, Query};

pub const DISCOVERY: &str = "https://api.audius.co";
pub const APP_NAME: &str = "Lite";

/// How long a discovered host is used before asking again.
const HOST_TTL: Duration = Duration::from_secs(3600);

static HOST: Mutex<Option<(Instant, String)>> = Mutex::new(None);

/// The first `https://` host of a discovery answer.
pub fn parse_hosts(v: &Json) -> Option<String> {
    v.get("data")?
        .as_array()?
        .iter()
        .filter_map(|h| h.as_str())
        .map(|h| h.trim_end_matches('/'))
        .find(|h| h.starts_with("https://") && !h.contains(' ') && h.len() < 200)
        .map(str::to_string)
}

/// An API host: the cached one, a freshly discovered one, or the discovery
/// host itself (it serves the API too).
pub async fn host() -> String {
    if let Ok(h) = HOST.lock() {
        if let Some((at, host)) = h.as_ref() {
            if at.elapsed() < HOST_TTL {
                return host.clone();
            }
        }
    }
    let found = get_json(DISCOVERY).await.ok().and_then(|v| parse_hosts(&v)).unwrap_or_else(|| DISCOVERY.to_string());
    if let Ok(mut h) = HOST.lock() {
        *h = Some((Instant::now(), found.clone()));
    }
    found
}

/// The genre names Audius uses for our genre ids.
pub fn genre_name(id: &str) -> Option<&'static str> {
    Some(match id {
        "ambient" => "Ambient",
        "blues" => "Blues",
        "classical" => "Classical",
        "electronic" => "Electronic",
        "folk" => "Folk",
        "hiphop" => "Hip-Hop/Rap",
        "jazz" => "Jazz",
        "lofi" => "Lo-Fi",
        "metal" => "Metal",
        "pop" => "Pop",
        "reggae" => "Reggae",
        "rock" => "Rock",
        "soundtrack" => "Soundtrack",
        "world" => "World",
        _ => return None,
    })
}

/// The Audius mood for our mood ids.
pub fn mood_name(id: &str) -> Option<&'static str> {
    Some(match id {
        "relaxed" => "Peaceful",
        "happy" => "Upbeat",
        "sad" => "Melancholy",
        "energetic" => "Energizing",
        "romantic" => "Romantic",
        "dark" => "Brooding",
        "epic" => "Stirring",
        _ => return None,
    })
}

/// The stream URL for a track id (it redirects to a content node).
pub fn stream_url(host: &str, id: &str) -> String {
    format!("{host}/v1/tracks/{}/stream?app_name={APP_NAME}", percent_encode(id))
}

fn s(v: &Json, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string()
}

fn artwork(v: &Json) -> String {
    let art = v.get("artwork");
    ["480x480", "150x150", "1000x1000"]
        .iter()
        .find_map(|k| art.and_then(|a| a.get(*k)).and_then(|x| x.as_str()).filter(|u| u.starts_with("https://")))
        .unwrap_or("")
        .to_string()
}

/// One track of an API answer; `None` when it cannot be streamed freely
/// (gated, unavailable, deleted).
pub fn parse_track(v: &Json, host: &str) -> Option<DTrack> {
    let id = s(v, "id");
    if !super::valid_plain_id(&id) {
        return None;
    }
    if v.get("is_streamable").and_then(|x| x.as_bool()) == Some(false)
        || v.get("is_stream_gated").and_then(|x| x.as_bool()) == Some(true)
        || v.get("is_delete").and_then(|x| x.as_bool()) == Some(true)
        || v.get("is_available").and_then(|x| x.as_bool()) == Some(false)
    {
        return None;
    }
    let title = s(v, "title");
    if title.is_empty() {
        return None;
    }
    let artist = v.get("user").map(|u| s(u, "name")).unwrap_or_default();
    let user_id = v.get("user").map(|u| s(u, "id")).unwrap_or_default();
    let artist_id = if super::valid_plain_id(&user_id) { format!("audius:u:{user_id}") } else { String::new() };
    let permalink = s(v, "permalink");
    let page_url = if permalink.starts_with('/') { format!("https://audius.co{permalink}") } else { String::new() };
    let license = s(v, "license");
    let license_url = super::license_name(&license).map(|_| license.clone()).unwrap_or_default();
    Some(DTrack {
        id: format!("audius:t:{id}"),
        source: "audius".into(),
        source_id: id.clone(),
        title,
        artist,
        artist_id,
        album: String::new(),
        genre: s(v, "genre"),
        track_no: 0,
        duration_s: v.get("duration").and_then(|x| x.as_i64()).unwrap_or(0),
        artwork: artwork(v),
        license: if license_url.is_empty() { license } else { super::license_name(&license_url).unwrap_or_default() },
        license_url,
        page_url,
        stream_url: stream_url(host, &id),
        downloadable: false,
        download_url: String::new(),
        ext: "mp3".into(),
    })
}

pub fn parse_tracks(v: &Json, host: &str) -> Vec<DTrack> {
    v.get("data")
        .and_then(|d| d.as_array())
        .map(|a| a.iter().filter_map(|t| parse_track(t, host)).collect())
        .unwrap_or_default()
}

pub fn parse_playlist(v: &Json) -> Option<DCollection> {
    let id = s(v, "id");
    if !super::valid_plain_id(&id) || v.get("is_private").and_then(|x| x.as_bool()) == Some(true) {
        return None;
    }
    let permalink = s(v, "permalink");
    Some(DCollection {
        id: format!("audius:p:{id}"),
        source: "audius".into(),
        title: s(v, "playlist_name"),
        artist: v.get("user").map(|u| s(u, "name")).unwrap_or_default(),
        year: s(v, "release_date").chars().take(4).collect(),
        artwork: artwork(v),
        tracks: v.get("track_count").and_then(|x| x.as_i64()).unwrap_or(0),
        license: String::new(),
        license_url: String::new(),
        page_url: if permalink.starts_with('/') { format!("https://audius.co{permalink}") } else { String::new() },
    })
}

pub fn parse_playlists(v: &Json) -> Vec<DCollection> {
    v.get("data")
        .and_then(|d| d.as_array())
        .map(|a| a.iter().filter_map(parse_playlist).collect())
        .unwrap_or_default()
}

/// The URL for a query (pure, for tests).
pub fn browse_url(host: &str, q: &Query) -> String {
    let limit = q.limit();
    let mut extra = q.offset_param();
    if let Some(g) = q.genre.and_then(genre_name) {
        extra.push_str(&format!("&genre={}", percent_encode(g)));
    }
    if let Some(m) = q.mood.and_then(mood_name) {
        extra.push_str(&format!("&mood={}", percent_encode(m)));
    }
    match q.view.as_str() {
        "playlists" => format!("{host}/v1/playlists/trending?app_name={APP_NAME}&limit={limit}{}", q.offset_param()),
        // A mood (with or without words) goes through search: trending has no mood filter.
        _ if !q.query.trim().is_empty() || q.mood.is_some() => format!(
            "{host}/v1/tracks/search?app_name={APP_NAME}&query={}&limit={limit}{extra}",
            percent_encode(q.query.trim())
        ),
        _ => format!("{host}/v1/tracks/trending?app_name={APP_NAME}&time=week&limit={limit}{extra}"),
    }
}

pub async fn browse(q: &Query) -> Result<Page, AppError> {
    let host = host().await;
    let url = browse_url(&host, q);
    let v = get_json(&url).await?;
    let mut page = Page { source: "audius".into(), ..Default::default() };
    if q.view == "playlists" {
        page.collections = parse_playlists(&v);
    } else {
        page.tracks = parse_tracks(&v, &host);
        page.tracks.truncate(q.limit());
    }
    Ok(page)
}

pub async fn track(id: &str) -> Result<DTrack, AppError> {
    let host = host().await;
    let v = get_json(&format!("{host}/v1/tracks/{}?app_name={APP_NAME}", percent_encode(id))).await?;
    v.get("data")
        .and_then(|d| parse_track(d, &host))
        .ok_or_else(|| AppError::NotFound("that Audius track cannot be streamed".into()))
}

pub async fn playlist(id: &str) -> Result<(DCollection, Vec<DTrack>), AppError> {
    let host = host().await;
    let meta = get_json(&format!("{host}/v1/playlists/{}?app_name={APP_NAME}", percent_encode(id))).await?;
    let info = meta
        .get("data")
        .and_then(|d| d.as_array().and_then(|a| a.first()).or(Some(d)))
        .and_then(parse_playlist)
        .ok_or_else(|| AppError::NotFound("playlist not found".into()))?;
    let list = get_json(&format!("{host}/v1/playlists/{}/tracks?app_name={APP_NAME}", percent_encode(id))).await?;
    let mut tracks = parse_tracks(&list, &host);
    tracks.truncate(200);
    for t in tracks.iter_mut() {
        t.album = info.title.clone();
    }
    Ok((info, tracks))
}

/// An artist's page: their name and picture, and their tracks, most played
/// first.
pub async fn artist(id: &str) -> Result<(DCollection, Vec<DTrack>), AppError> {
    let host = host().await;
    let meta = get_json(&format!("{host}/v1/users/{}?app_name={APP_NAME}", percent_encode(id))).await?;
    let user = meta.get("data").ok_or_else(|| AppError::NotFound("artist not found".into()))?;
    let list = get_json(&format!(
        "{host}/v1/users/{}/tracks?app_name={APP_NAME}&sort_method=plays&limit=100",
        percent_encode(id)
    ))
    .await?;
    let tracks = parse_tracks(&list, &host);
    Ok((parse_artist(id, user, tracks.len()), tracks))
}

/// The artist's card from `/v1/users/{id}` (pure, for tests).
pub fn parse_artist(id: &str, user: &Json, tracks: usize) -> DCollection {
    let picture = user.get("profile_picture");
    let artwork = ["480x480", "150x150", "1000x1000"]
        .iter()
        .find_map(|k| picture.and_then(|a| a.get(*k)).and_then(|x| x.as_str()).filter(|u| u.starts_with("https://")))
        .unwrap_or("")
        .to_string();
    let handle = s(user, "handle");
    DCollection {
        id: format!("audius:u:{id}"),
        source: "audius".into(),
        title: s(user, "name"),
        artist: String::new(),
        year: String::new(),
        artwork,
        tracks: tracks as i64,
        license: String::new(),
        license_url: String::new(),
        page_url: if super::valid_plain_id(&handle) { format!("https://audius.co/{handle}") } else { String::new() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Json {
        json!({ "data": [
            {
                "id": "Q4WOa29", "title": "sinto music django style", "genre": "Jazz", "mood": "Tender",
                "duration": 226, "is_streamable": true, "is_stream_gated": false, "license": null,
                "permalink": "/malaver/sinto-music-django-style",
                "artwork": { "150x150": "https://cdn.example/150.jpg", "480x480": "https://cdn.example/480.jpg" },
                "user": { "id": "nlGNe", "name": "malaver", "handle": "malaver" }
            },
            { "id": "gated1", "title": "Gated", "is_stream_gated": true, "user": { "name": "x" } },
            { "id": "nostream", "title": "Nope", "is_streamable": false },
            { "id": "../bad", "title": "Bad id" },
            {
                "id": "cc1", "title": "Free", "duration": 10, "license": "http://creativecommons.org/licenses/by/4.0/",
                "artwork": { "480x480": "http://insecure.example/a.jpg" }, "user": { "name": "Y" }
            }
        ]})
    }

    #[test]
    fn an_artist_page_has_their_name_picture_and_link() {
        let user = json!({ "id": "nlGNe", "name": "malaver", "handle": "malaver",
            "profile_picture": { "150x150": "https://cdn.example/p150.jpg", "480x480": "https://cdn.example/p480.jpg" } });
        let c = parse_artist("nlGNe", &user, 12);
        assert_eq!(c.id, "audius:u:nlGNe");
        assert_eq!(c.title, "malaver");
        assert_eq!(c.artwork, "https://cdn.example/p480.jpg");
        assert_eq!(c.tracks, 12);
        assert_eq!(c.page_url, "https://audius.co/malaver");
        assert!(parse_artist("x", &json!({ "name": "a", "handle": "../x" }), 0).page_url.is_empty());
    }

    #[test]
    fn tracks_parse_and_skip_what_cannot_stream() {
        let tracks = parse_tracks(&sample(), "https://api.audius.co");
        assert_eq!(tracks.len(), 2);
        let t = &tracks[0];
        assert_eq!(t.id, "audius:t:Q4WOa29");
        assert_eq!(t.artist, "malaver");
        assert_eq!(t.artist_id, "audius:u:nlGNe");
        assert_eq!(t.duration_s, 226);
        assert_eq!(t.artwork, "https://cdn.example/480.jpg");
        assert_eq!(t.page_url, "https://audius.co/malaver/sinto-music-django-style");
        assert_eq!(t.stream_url, "https://api.audius.co/v1/tracks/Q4WOa29/stream?app_name=Lite");
        assert!(!t.downloadable);
        let cc = &tracks[1];
        assert_eq!(cc.license, "CC BY 4.0");
        assert_eq!(cc.artwork, "", "no plain-http artwork");
        assert!(!super::super::may_download(cc), "Audius is never downloaded");
    }

    #[test]
    fn hosts_playlists_and_urls() {
        assert_eq!(parse_hosts(&json!({"data": ["http://x", "https://dn1.example/"]})).as_deref(), Some("https://dn1.example"));
        assert_eq!(parse_hosts(&json!({"data": []})), None);
        let pl = parse_playlists(&json!({"data": [
            {"id": "DOPRl", "playlist_name": "Hot & New", "track_count": 18, "user": {"name": "Audius"}, "permalink": "/audius/playlist/hot"},
            {"id": "priv", "playlist_name": "Private", "is_private": true}
        ]}));
        assert_eq!(pl.len(), 1);
        assert_eq!(pl[0].id, "audius:p:DOPRl");
        assert_eq!(pl[0].tracks, 18);

        let h = "https://api.audius.co";
        let q = Query { genre: Some("jazz"), ..Default::default() };
        assert_eq!(browse_url(h, &q), "https://api.audius.co/v1/tracks/trending?app_name=Lite&time=week&limit=24&genre=Jazz");
        let q = Query { genre: Some("jazz"), mood: Some("relaxed"), ..Default::default() };
        assert!(browse_url(h, &q).contains("/v1/tracks/search?app_name=Lite&query=&limit=24&genre=Jazz&mood=Peaceful"));
        let q = Query { query: "lofi beats".into(), limit: 5, ..Default::default() };
        assert!(browse_url(h, &q).contains("query=lofi%20beats&limit=5"));
        let q = Query { view: "playlists".into(), ..Default::default() };
        assert!(browse_url(h, &q).contains("/v1/playlists/trending"));
        // "Load more" asks for the next page.
        let q = Query { genre: Some("jazz"), limit: 30, offset: 30, ..Default::default() };
        assert_eq!(browse_url(h, &q), "https://api.audius.co/v1/tracks/trending?app_name=Lite&time=week&limit=30&offset=30&genre=Jazz");
        let q = Query { view: "playlists".into(), offset: 24, ..Default::default() };
        assert!(browse_url(h, &q).ends_with("&limit=24&offset=24"));
    }

    #[test]
    #[ignore = "live: reaches api.audius.co"]
    fn live_trending_and_stream() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let page = browse(&Query { genre: Some("jazz"), limit: 5, ..Default::default() }).await.unwrap();
            assert!(!page.tracks.is_empty());
            let first = &page.tracks[0];
            let again = track(&first.source_id).await.unwrap();
            assert_eq!(again.id, first.id);
            let resp = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap()
                .get(&first.stream_url)
                .send()
                .await
                .unwrap();
            assert!(resp.status().is_redirection() || resp.status().is_success(), "{}", resp.status());
        });
    }
}
