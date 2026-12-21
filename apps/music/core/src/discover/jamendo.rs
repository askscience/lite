//! Jamendo (https://www.jamendo.com): Creative Commons music, through the
//! API v3 at `api.jamendo.com`, with the user's own client ID only.
//!
//! No key ships with LiteAura. The user creates one on the Jamendo
//! developer site and enters it in the Music settings; it is kept per user
//! in `music_settings` (`jamendo_client_id`), shown masked, and sent only to
//! `api.jamendo.com`: stream URLs are built from the track id alone (the
//! storage host serves them without a key) and download URLs lose any key
//! or app parameter before they are stored or fetched.

use serde_json::Value as Json;

use lite_compat::errors::AppError;
use lite_compat::services::percent_encode;

use super::{get_json, DCollection, DTrack, Page, Query};

pub const API: &str = "https://api.jamendo.com/v3.0";
/// Where the user gets a client ID.
pub const DEVELOPER_URL: &str = "https://devportal.jamendo.com/";
/// The `music_settings` key holding the user's client ID.
pub const SETTING: &str = "jamendo_client_id";

/// A plausible client ID: 6 to 64 letters and digits.
pub fn valid_key(k: &str) -> bool {
    (6..=64).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric())
}

/// The key as the window shows it once saved: only its last two characters.
pub fn mask(k: &str) -> String {
    let n = k.chars().count();
    if n <= 2 {
        return "•".repeat(n.max(4));
    }
    let tail: String = k.chars().skip(n - 2).collect();
    format!("{}{tail}", "•".repeat((n - 2).min(10)))
}

/// Our genre ids → Jamendo tags.
pub fn genre_tag(id: &str) -> Option<&'static str> {
    Some(match id {
        "ambient" => "ambient",
        "blues" => "blues",
        "classical" => "classical",
        "electronic" => "electronic",
        "folk" => "folk",
        "hiphop" => "hiphop",
        "jazz" => "jazz",
        "lofi" => "lounge",
        "metal" => "metal",
        "pop" => "pop",
        "reggae" => "reggae",
        "rock" => "rock",
        "soundtrack" => "soundtrack",
        "world" => "world",
        _ => return None,
    })
}

/// Our mood ids → Jamendo mood tags.
pub fn mood_tag(id: &str) -> Option<&'static str> {
    Some(match id {
        "relaxed" => "relaxation",
        "happy" => "happy",
        "sad" => "sad",
        "energetic" => "energetic",
        "romantic" => "romantic",
        "dark" => "dark",
        "epic" => "epic",
        _ => return None,
    })
}

/// A track's stream URL, without any key.
pub fn stream_url(id: &str) -> String {
    format!("https://prod-1.storage.jamendo.com/?trackid={}&format=mp31", percent_encode(id))
}

/// A download URL on a Jamendo host, over https, with no key or app
/// parameter left in it.
pub fn download_url_ok(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?']).next().unwrap_or("");
    (host == "jamendo.com" || host.ends_with(".jamendo.com"))
        && host != "api.jamendo.com"
        && !url.contains("client_id")
        && !url.contains("from=")
}

/// Drop `client_id` and `from` (which can carry `app-<client id>`) from a
/// URL the API returned.
pub fn strip_key(url: &str) -> String {
    let Some((base, query)) = url.split_once('?') else { return url.to_string() };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|p| {
            let k = p.split('=').next().unwrap_or("");
            !p.is_empty() && k != "client_id" && k != "from"
        })
        .collect();
    if kept.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", kept.join("&"))
    }
}

fn s(v: &Json, k: &str) -> String {
    match v.get(k) {
        Some(Json::String(x)) => x.trim().to_string(),
        Some(Json::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// The API's answer, or its error message.
pub fn check(v: &Json) -> Result<(), String> {
    let h = v.get("headers").cloned().unwrap_or(Json::Null);
    if h.get("status").and_then(|x| x.as_str()) == Some("success") {
        Ok(())
    } else {
        let msg = h.get("error_message").and_then(|x| x.as_str()).unwrap_or("Jamendo refused the request");
        Err(msg.trim_end_matches('.').to_string())
    }
}

pub fn parse_track(v: &Json) -> Option<DTrack> {
    let id = s(v, "id");
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let title = s(v, "name");
    if title.is_empty() {
        return None;
    }
    let license_url = s(v, "license_ccurl");
    let license = super::license_name(&license_url).unwrap_or_default();
    let allowed = v.get("audiodownload_allowed").and_then(|x| x.as_bool()).unwrap_or(false);
    let dl = strip_key(&s(v, "audiodownload"));
    let download_url = if allowed && download_url_ok(&dl) {
        dl
    } else if allowed {
        format!("https://prod-1.storage.jamendo.com/download/track/{id}/mp32/")
    } else {
        String::new()
    };
    let artwork = [s(v, "album_image"), s(v, "image")].into_iter().find(|u| u.starts_with("https://")).unwrap_or_default();
    let genre = v
        .pointer("/musicinfo/tags/genres")
        .and_then(|g| g.as_array())
        .and_then(|a| a.first())
        .and_then(|g| g.as_str())
        .unwrap_or("")
        .to_string();
    let share = strip_key(&s(v, "shareurl"));
    Some(DTrack {
        id: format!("jamendo:t:{id}"),
        source: "jamendo".into(),
        source_id: id.clone(),
        title,
        artist: s(v, "artist_name"),
        artist_id: {
            let a = s(v, "artist_id");
            if !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()) { format!("jamendo:r:{a}") } else { String::new() }
        },
        album: s(v, "album_name"),
        genre,
        track_no: v.get("position").and_then(|x| x.as_i64()).unwrap_or(0),
        duration_s: v.get("duration").and_then(|x| x.as_i64()).unwrap_or(0),
        artwork,
        license,
        license_url,
        page_url: if share.starts_with("https://") { share } else { format!("https://www.jamendo.com/track/{id}") },
        stream_url: stream_url(&id),
        downloadable: allowed && !download_url.is_empty(),
        download_url,
        ext: "mp3".into(),
    })
}

pub fn parse_tracks(v: &Json) -> Result<Vec<DTrack>, String> {
    check(v)?;
    Ok(v.get("results").and_then(|r| r.as_array()).map(|a| a.iter().filter_map(parse_track).collect()).unwrap_or_default())
}

/// The URL for a query (pure, for tests); the key goes only here.
pub fn tracks_url(key: &str, q: &Query, with_lang: bool) -> String {
    let mut url = format!(
        "{API}/tracks/?client_id={}&format=json&limit={}&include=musicinfo+licenses&imagesize=300&audioformat=mp31",
        percent_encode(key),
        q.limit()
    );
    url.push_str(&q.offset_param());
    let mut tags: Vec<&str> = Vec::new();
    if let Some(g) = q.genre.and_then(genre_tag) {
        tags.push(g);
    }
    if let Some(m) = q.mood.and_then(mood_tag) {
        tags.push(m);
    }
    if !tags.is_empty() {
        url.push_str(&format!("&fuzzytags={}", tags.join("+")));
    }
    let words = q.query.trim();
    if !words.is_empty() {
        url.push_str(&format!("&search={}", percent_encode(words)));
        url.push_str("&order=relevance");
    } else if q.view == "featured" {
        url.push_str("&featured=1&order=releasedate_desc");
    } else {
        url.push_str("&order=popularity_week");
    }
    if with_lang {
        if let Some((code, _, _)) = super::language(&q.lang) {
            url.push_str(&format!("&lang={code}"));
        }
    }
    url
}

async fn tracks(url: &str) -> Result<Vec<DTrack>, AppError> {
    let v = get_json(url).await?;
    parse_tracks(&v).map_err(|e| AppError::BadRequest(format!("Jamendo: {e}")))
}

pub async fn browse(key: &str, q: &Query) -> Result<Page, AppError> {
    // Suggestions prefer songs in the desktop language; too few fall back to
    // every language.
    let suggest = q.offset() == 0 && q.query.trim().is_empty() && super::language(&q.lang).is_some_and(|l| l.0 != "en");
    let mut list = Vec::new();
    if suggest {
        list = tracks(&tracks_url(key, q, true)).await?;
    }
    if list.len() < 6 {
        let more = tracks(&tracks_url(key, q, false)).await?;
        for t in more {
            if !list.iter().any(|x: &DTrack| x.id == t.id) {
                list.push(t);
            }
        }
    }
    list.truncate(q.limit());
    Ok(Page { source: "jamendo".into(), tracks: list, collections: Vec::new() })
}

pub async fn track(key: &str, id: &str) -> Result<DTrack, AppError> {
    let url = format!(
        "{API}/tracks/?client_id={}&format=json&id={}&include=musicinfo+licenses&imagesize=300&audioformat=mp31",
        percent_encode(key),
        percent_encode(id)
    );
    tracks(&url).await?.into_iter().next().ok_or_else(|| AppError::NotFound("Jamendo has no such track".into()))
}

pub async fn album(key: &str, id: &str) -> Result<(DCollection, Vec<DTrack>), AppError> {
    let url = format!(
        "{API}/tracks/?client_id={}&format=json&album_id={}&limit=100&order=position&include=musicinfo+licenses&imagesize=300&audioformat=mp31",
        percent_encode(key),
        percent_encode(id)
    );
    let list = tracks(&url).await?;
    let first = list.first().ok_or_else(|| AppError::NotFound("Jamendo has no such album".into()))?;
    let info = DCollection {
        id: format!("jamendo:a:{id}"),
        source: "jamendo".into(),
        title: first.album.clone(),
        artist: first.artist.clone(),
        year: String::new(),
        artwork: first.artwork.clone(),
        tracks: list.len() as i64,
        license: first.license.clone(),
        license_url: first.license_url.clone(),
        page_url: format!("https://www.jamendo.com/album/{id}"),
    };
    Ok((info, list))
}

/// An artist's page: their tracks, most popular first, and the artist's
/// name and picture.
pub async fn artist(key: &str, id: &str) -> Result<(DCollection, Vec<DTrack>), AppError> {
    let url = format!(
        "{API}/tracks/?client_id={}&format=json&artist_id={}&limit=100&order=popularity_total&include=musicinfo+licenses&imagesize=300&audioformat=mp31",
        percent_encode(key),
        percent_encode(id)
    );
    let list = tracks(&url).await?;
    let meta = get_json(&format!(
        "{API}/artists/?client_id={}&format=json&id={}",
        percent_encode(key),
        percent_encode(id)
    ))
    .await
    .ok();
    let found = meta.as_ref().and_then(|v| v.pointer("/results/0")).cloned().unwrap_or(Json::Null);
    let name = Some(s(&found, "name")).filter(|n| !n.is_empty()).or_else(|| list.first().map(|t| t.artist.clone())).unwrap_or_default();
    if name.is_empty() && list.is_empty() {
        return Err(AppError::NotFound("Jamendo has no such artist".into()));
    }
    let image = s(&found, "image");
    let info = DCollection {
        id: format!("jamendo:r:{id}"),
        source: "jamendo".into(),
        title: name,
        artist: String::new(),
        year: String::new(),
        artwork: if image.starts_with("https://") { image } else { list.first().map(|t| t.artwork.clone()).unwrap_or_default() },
        tracks: list.len() as i64,
        license: String::new(),
        license_url: String::new(),
        page_url: format!("https://www.jamendo.com/artist/{id}"),
    };
    Ok((info, list))
}

/// Whether Jamendo accepts this client ID (one tiny request).
pub async fn test_key(key: &str) -> Result<(), String> {
    if !valid_key(key) {
        return Err("a client ID is 6 to 64 letters and digits".into());
    }
    let url = format!("{API}/tracks/?client_id={}&format=json&limit=1", percent_encode(key));
    let v = get_json(&url).await.map_err(|e| e.to_string())?;
    check(&v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Json {
        json!({
            "headers": { "status": "success", "code": 0, "results_count": 2 },
            "results": [
                {
                    "id": "1532771", "name": "Lazy Afternoon", "duration": 183, "artist_name": "Trio", "artist_id": "7872",
                    "album_name": "Sunday", "album_id": "145774", "position": 3,
                    "album_image": "https://usercontent.jamendo.com/?type=album&id=145774&width=300",
                    "audio": "https://prod-1.storage.jamendo.com/?trackid=1532771&format=mp31&from=app-abc123xyz",
                    "audiodownload": "https://prod-1.storage.jamendo.com/download/track/1532771/mp32/?from=app-abc123xyz",
                    "audiodownload_allowed": true,
                    "license_ccurl": "http://creativecommons.org/licenses/by-nc-sa/3.0/",
                    "shareurl": "https://www.jamendo.com/track/1532771",
                    "musicinfo": { "tags": { "genres": ["jazz"] } }
                },
                {
                    "id": 99, "name": "No download", "duration": 60, "artist_name": "B",
                    "audiodownload_allowed": false, "license_ccurl": "http://creativecommons.org/licenses/by-nd/3.0/"
                },
                { "id": "x1", "name": "bad id" }
            ]
        })
    }

    #[test]
    fn tracks_parse_without_leaking_the_key() {
        let tracks = parse_tracks(&sample()).unwrap();
        assert_eq!(tracks.len(), 2);
        let t = &tracks[0];
        assert_eq!(t.id, "jamendo:t:1532771");
        assert_eq!(t.artist_id, "jamendo:r:7872");
        assert_eq!(tracks[1].artist_id, "", "no artist id in the answer");
        assert_eq!(t.license, "CC BY-NC-SA 3.0");
        assert_eq!(t.genre, "jazz");
        assert_eq!(t.track_no, 3);
        assert_eq!(t.stream_url, "https://prod-1.storage.jamendo.com/?trackid=1532771&format=mp31");
        assert_eq!(t.download_url, "https://prod-1.storage.jamendo.com/download/track/1532771/mp32/");
        assert!(t.downloadable && super::super::may_download(t));
        for u in [&t.stream_url, &t.download_url, &t.page_url, &t.artwork] {
            assert!(!u.contains("abc123xyz"), "{u}");
        }
        assert!(!tracks[1].downloadable);
        assert!(!super::super::may_download(&tracks[1]));
    }

    #[test]
    fn errors_keys_and_urls() {
        let err = json!({"headers": {"status": "failed", "code": 5, "error_message": "Jamendo Api Invalid Client Id Error."}, "results": []});
        assert_eq!(parse_tracks(&err).unwrap_err(), "Jamendo Api Invalid Client Id Error");
        assert!(valid_key("b6747d04"));
        assert!(!valid_key("short"));
        assert!(!valid_key("has space1"));
        assert!(!valid_key("a&b=c1234"));
        assert_eq!(mask("b6747d04"), "••••••04");
        assert!(!mask("abcdef123456").contains("abcdef"));
        assert_eq!(strip_key("https://x.jamendo.com/a?client_id=k&b=1&from=app-k"), "https://x.jamendo.com/a?b=1");
        assert!(download_url_ok("https://prod-1.storage.jamendo.com/download/track/1/mp32/"));
        assert!(!download_url_ok("https://api.jamendo.com/v3.0/x"));
        assert!(!download_url_ok("https://jamendo.com.evil.example/x"));
        assert!(!download_url_ok("http://prod-1.storage.jamendo.com/x"));

        let q = Query { genre: Some("jazz"), mood: Some("relaxed"), lang: "it".into(), ..Default::default() };
        let url = tracks_url("KEY123", &q, true);
        assert!(url.starts_with("https://api.jamendo.com/v3.0/tracks/?client_id=KEY123&"));
        assert!(url.contains("&fuzzytags=jazz+relaxation"));
        assert!(url.contains("&order=popularity_week"));
        assert!(url.ends_with("&lang=it"));
        assert!(!tracks_url("KEY123", &q, false).contains("lang="));
        let q = Query { query: "piano".into(), ..Default::default() };
        assert!(tracks_url("K12345", &q, false).contains("&search=piano&order=relevance"));
        let q = Query { limit: 30, offset: 60, ..Default::default() };
        assert!(tracks_url("K12345", &q, false).contains("&limit=30&include=musicinfo+licenses&imagesize=300&audioformat=mp31&offset=60"));
    }

    #[test]
    #[ignore = "live: needs JAMENDO_CLIENT_ID"]
    fn live_with_a_key() {
        let Ok(key) = std::env::var("JAMENDO_CLIENT_ID") else { return };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            test_key(&key).await.unwrap();
            let page = browse(&key, &Query { genre: Some("jazz"), limit: 5, ..Default::default() }).await.unwrap();
            assert!(!page.tracks.is_empty());
            assert!(!page.tracks[0].stream_url.contains(&key));
        });
    }
}
