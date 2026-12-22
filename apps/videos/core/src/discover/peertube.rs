//! PeerTube: videos published on the federated PeerTube instances.
//!
//! Sepia Search (https://sepiasearch.org, run by Framasoft) indexes the
//! public instances; a search or a category lists videos from all of them.
//! Each video then plays from its own instance: `GET
//! https://<host>/api/v1/videos/<uuid>` lists its files, of which the
//! tallest MP4 up to 1080 lines plays (a web video, or the fragmented MP4
//! of its HLS playlist, which carries the audio too). No key anywhere; only
//! videos marked safe for work are asked for.

use serde_json::Value as Json;

use lite_compat::errors::AppError;
use lite_compat::services::percent_encode;

use super::{clip, get_json, safe_https, DVideo, Page, Query};

pub const SEARCH: &str = "https://sepiasearch.org/api/v1/search/videos";

pub const VIEWS: &[&str] = &["popular", "recent", "films", "science", "education", "animals", "art"];

/// PeerTube's own category ids.
fn category(view: &str) -> Option<u32> {
    Some(match view {
        "films" => 2,
        "art" => 4,
        "education" => 13,
        "science" => 15,
        "animals" => 16,
        _ => return None,
    })
}

/// PeerTube's licence ids → short names.
pub fn licence_name(id: i64) -> &'static str {
    match id {
        1 => "CC BY",
        2 => "CC BY-SA",
        3 => "CC BY-ND",
        4 => "CC BY-NC",
        5 => "CC BY-NC-SA",
        6 => "CC BY-NC-ND",
        7 => "Public domain",
        _ => "",
    }
}

fn licence_url(id: i64) -> &'static str {
    match id {
        1 => "https://creativecommons.org/licenses/by/4.0/",
        2 => "https://creativecommons.org/licenses/by-sa/4.0/",
        3 => "https://creativecommons.org/licenses/by-nd/4.0/",
        4 => "https://creativecommons.org/licenses/by-nc/4.0/",
        5 => "https://creativecommons.org/licenses/by-nc-sa/4.0/",
        6 => "https://creativecommons.org/licenses/by-nc-nd/4.0/",
        7 => "https://creativecommons.org/publicdomain/zero/1.0/",
        _ => "",
    }
}

/// A host name the plugin may call: a public DNS name, no port, no IP
/// literal, no `localhost` (the instance comes from a search index).
pub fn valid_host(h: &str) -> bool {
    let h = h.trim();
    h.len() <= 253
        && h.contains('.')
        && !h.starts_with('.')
        && !h.ends_with('.')
        && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !h.split('.').all(|p| p.chars().all(|c| c.is_ascii_digit()))
        && !h.eq_ignore_ascii_case("localhost")
        && !h.to_ascii_lowercase().ends_with(".local")
        && !h.to_ascii_lowercase().ends_with(".internal")
}

fn valid_uuid(u: &str) -> bool {
    u.len() == 36 && u.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// `<host>/<uuid>` → (host, uuid).
pub fn split_id(rest: &str) -> Option<(String, String)> {
    let (host, uuid) = rest.split_once('/')?;
    (valid_host(host) && valid_uuid(uuid)).then(|| (host.to_ascii_lowercase(), uuid.to_ascii_lowercase()))
}

pub fn search_url(q: &Query) -> String {
    let mut url = format!("{SEARCH}?count={}&start={}&nsfw=false", q.limit(), q.offset());
    let words = q.query.trim();
    if !words.is_empty() {
        url.push_str(&format!("&search={}&sort=-match", percent_encode(&clip(words, 200))));
        return url;
    }
    let view = q.view_or(VIEWS);
    url.push_str(if view == "recent" { "&sort=-publishedAt" } else { "&sort=-views" });
    if let Some(c) = category(view) {
        url.push_str(&format!("&categoryOneOf={c}"));
    }
    url
}

fn s(v: &Json, ptr: &str) -> String {
    v.pointer(ptr).and_then(|x| x.as_str()).unwrap_or("").trim().to_string()
}

fn base_video(v: &Json, host_hint: Option<&str>) -> Option<DVideo> {
    let uuid = s(v, "/uuid");
    let host = host_hint.map(str::to_string).unwrap_or_else(|| s(v, "/channel/host"));
    let host = host.to_ascii_lowercase();
    if !valid_host(&host) || !valid_uuid(&uuid) {
        return None;
    }
    let lic = v.pointer("/licence/id").and_then(|x| x.as_i64()).unwrap_or(0);
    let year = s(v, "/originallyPublishedAt");
    let year = if year.is_empty() { s(v, "/publishedAt") } else { year };
    let thumb = {
        let direct = s(v, "/thumbnailUrl");
        if safe_https(&direct).is_some() {
            direct
        } else {
            let path = s(v, "/thumbnailPath");
            if path.starts_with('/') { format!("https://{host}{path}") } else { String::new() }
        }
    };
    let author = {
        let c = s(v, "/channel/displayName");
        if c.is_empty() { s(v, "/account/displayName") } else { c }
    };
    Some(DVideo {
        id: format!("peertube:{host}/{uuid}"),
        source: "peertube".into(),
        source_id: format!("{host}/{uuid}"),
        title: clip(&s(v, "/name"), 300),
        author: clip(&author, 200),
        year: year.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0),
        duration_s: v.get("duration").and_then(|d| d.as_i64()).unwrap_or(0),
        artwork: thumb,
        description: clip(&s(v, "/description"), 4000),
        license: licence_name(lic).into(),
        license_url: licence_url(lic).into(),
        page_url: format!("https://{host}/w/{uuid}"),
        ..Default::default()
    })
}

pub fn parse_search(v: &Json) -> (Vec<DVideo>, usize) {
    let total = v.get("total").and_then(|t| t.as_u64()).unwrap_or(0) as usize;
    let list = v
        .get("data")
        .and_then(|d| d.as_array())
        .into_iter()
        .flatten()
        .filter(|x| x.get("isLive").and_then(|l| l.as_bool()) != Some(true))
        .filter(|x| x.get("nsfw").and_then(|l| l.as_bool()) != Some(true))
        .filter_map(|x| base_video(x, None))
        .filter(|x| !x.title.is_empty())
        .collect();
    (list, total)
}

pub async fn browse(q: &Query) -> Result<Page, AppError> {
    let v = get_json(&search_url(q)).await?;
    let (videos, total) = parse_search(&v);
    Ok(Page {
        source: "peertube".into(),
        view: if q.query.trim().is_empty() { q.view_or(VIEWS).into() } else { String::new() },
        has_more: q.offset() + q.limit() < total.min(1000),
        videos,
    })
}

/// The tallest MP4 with sound up to 1080 lines, from the web videos or the
/// HLS playlist's fragmented files.
pub fn pick_file(v: &Json) -> Option<String> {
    let mut best: Option<(i64, String)> = None;
    let mut consider = |f: &Json| {
        let url = f.get("fileUrl").and_then(|u| u.as_str()).unwrap_or("");
        let res = f.pointer("/resolution/id").and_then(|r| r.as_i64()).unwrap_or(0);
        let audio_only = res == 0 || f.get("hasVideo").and_then(|x| x.as_bool()) == Some(false);
        let silent = f.get("hasAudio").and_then(|x| x.as_bool()) == Some(false);
        if audio_only || silent || res > 1080 || safe_https(url).is_none() || !url.to_ascii_lowercase().contains(".mp4") {
            return false;
        }
        if best.as_ref().is_none_or(|(r, _)| res > *r) {
            best = Some((res, url.to_string()));
        }
        true
    };
    let mut found_web = false;
    for f in v.get("files").and_then(|f| f.as_array()).into_iter().flatten() {
        found_web |= consider(f);
    }
    if !found_web {
        for p in v.get("streamingPlaylists").and_then(|f| f.as_array()).into_iter().flatten() {
            for f in p.get("files").and_then(|f| f.as_array()).into_iter().flatten() {
                consider(f);
            }
        }
    }
    best.map(|(_, u)| u)
}

pub async fn detail(rest: &str) -> Result<DVideo, AppError> {
    let (host, uuid) = split_id(rest).ok_or_else(|| AppError::BadRequest("unknown video".into()))?;
    let v = get_json(&format!("https://{host}/api/v1/videos/{uuid}")).await?;
    let mut out = base_video(&v, Some(&host)).ok_or_else(|| AppError::NotFound("video not found".into()))?;
    out.stream_url = pick_file(&v).ok_or_else(|| AppError::NotFound("this video has no file the player can open".into()))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hosts_must_be_public_names() {
        assert!(valid_host("video.blender.org"));
        assert!(!valid_host("localhost"));
        assert!(!valid_host("192.168.1.2"));
        assert!(!valid_host("printer.local"));
        assert!(!valid_host("evil.org:8080"));
        assert!(!valid_host("x/y.org"));
        assert!(split_id("video.blender.org/b29290cc-dc51-4a12-bcb2-2aa5fece7605").is_some());
        assert!(split_id("video.blender.org/../../etc").is_none());
    }

    #[test]
    fn urls_follow_the_view_or_the_search() {
        let u = search_url(&Query { view: "science".into(), ..Default::default() });
        assert!(u.contains("categoryOneOf=15") && u.contains("sort=-views") && u.contains("nsfw=false"), "{u}");
        let u = search_url(&Query { view: "recent".into(), ..Default::default() });
        assert!(u.contains("sort=-publishedAt") && !u.contains("categoryOneOf"), "{u}");
        let u = search_url(&Query { query: "open movie".into(), offset: 24, ..Default::default() });
        assert!(u.contains("search=open%20movie") && u.contains("start=24"), "{u}");
    }

    #[test]
    fn search_results_and_files_are_read() {
        let v = json!({ "total": 2, "data": [
            { "uuid": "b29290cc-dc51-4a12-bcb2-2aa5fece7605", "name": "Sprite Fright", "duration": 629,
              "thumbnailPath": "/lazy-static/thumbnails/x.jpg", "publishedAt": "2021-10-29T10:00:00Z",
              "licence": { "id": 1 }, "channel": { "host": "video.blender.org", "displayName": "Blender Studio" } },
            { "uuid": "b29290cc-dc51-4a12-bcb2-2aa5fece7606", "name": "Live", "isLive": true, "channel": { "host": "a.org" } }
        ] });
        let (list, total) = parse_search(&v);
        assert_eq!(total, 2);
        assert_eq!(list.len(), 1);
        let d = &list[0];
        assert_eq!(d.id, "peertube:video.blender.org/b29290cc-dc51-4a12-bcb2-2aa5fece7605");
        assert_eq!(d.artwork, "https://video.blender.org/lazy-static/thumbnails/x.jpg");
        assert_eq!((d.license.as_str(), d.year, d.author.as_str()), ("CC BY", 2021, "Blender Studio"));

        let files = json!({
            "files": [],
            "streamingPlaylists": [ { "files": [
                { "resolution": { "id": 2160 }, "fileUrl": "https://h.org/a-2160-fragmented.mp4" },
                { "resolution": { "id": 720 }, "fileUrl": "https://h.org/a-720-fragmented.mp4", "hasAudio": true, "hasVideo": true },
                { "resolution": { "id": 0 }, "fileUrl": "https://h.org/a-0.mp4" }
            ] } ]
        });
        assert_eq!(pick_file(&files).as_deref(), Some("https://h.org/a-720-fragmented.mp4"));
        let files = json!({ "files": [
            { "resolution": { "id": 480 }, "fileUrl": "https://h.org/w-480.mp4" },
            { "resolution": { "id": 1080 }, "fileUrl": "https://h.org/w-1080.mp4" }
        ] });
        assert_eq!(pick_file(&files).as_deref(), Some("https://h.org/w-1080.mp4"));
        assert_eq!(pick_file(&json!({ "files": [ { "resolution": { "id": 720 }, "fileUrl": "http://h.org/x.mp4" } ] })), None);
    }
}
