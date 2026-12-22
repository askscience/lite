//! The NASA Image and Video Library (https://images.nasa.gov): NASA's videos,
//! public domain.
//!
//! No key. `images-api.nasa.gov/search?media_type=video` lists videos (title,
//! description, centre, date, a still); each video's `collection.json` lists
//! its files, of which an MP4 rendition plays (`~large` or `~medium` before
//! the much heavier original) and an `.srt`, when there is one, gives the
//! subtitles. The asset host answers plain `http://` links in that list:
//! they are rewritten to `https://`, which it serves too.

use serde_json::Value as Json;

use lite_compat::errors::AppError;
use lite_compat::services::percent_encode;

use super::{clip, get_json, safe_https, DVideo, Page, Query};

pub const API: &str = "https://images-api.nasa.gov";
pub const ASSETS: &str = "https://images-assets.nasa.gov";

pub const VIEWS: &[&str] = &["space", "earth", "mars", "moon", "launches", "telescopes"];

fn view_query(view: &str) -> &'static str {
    match view {
        "earth" => "earth",
        "mars" => "mars",
        "moon" => "moon apollo",
        "launches" => "launch",
        "telescopes" => "telescope",
        _ => "space",
    }
}

/// NASA ids are letters, digits, spaces and a little punctuation.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && !id.contains("..")
        && !id.starts_with('.')
        && id.chars().all(|c| c.is_alphanumeric() || " -_.,()&'".contains(c))
}

pub fn search_url(q: &Query) -> String {
    let words = q.query.trim();
    let terms = if words.is_empty() { view_query(q.view_or(VIEWS)).to_string() } else { clip(words, 200) };
    let size = q.limit();
    let page = q.offset() / size + 1;
    format!("{API}/search?media_type=video&q={}&page_size={size}&page={page}", percent_encode(&terms))
}

fn asset_base(id: &str) -> String {
    format!("{ASSETS}/video/{}", percent_encode(id))
}

fn https(url: &str) -> String {
    let u = url.trim().replace(' ', "%20");
    match u.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => u,
    }
}

pub fn parse_item(it: &Json) -> Option<DVideo> {
    let d = it.pointer("/data/0")?;
    let s = |k: &str| d.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let id = s("nasa_id");
    if !valid_id(&id) {
        return None;
    }
    let preview = it
        .get("links")
        .and_then(|l| l.as_array())
        .into_iter()
        .flatten()
        .filter_map(|l| l.get("href").and_then(|h| h.as_str()))
        .map(https)
        .find(|h| h.contains("~medium.jpg") || h.contains("~thumb.jpg") || h.ends_with(".jpg"))
        .and_then(|h| safe_https(&h))
        .unwrap_or_default();
    let center = s("center");
    Some(DVideo {
        id: format!("nasa:{id}"),
        source: "nasa".into(),
        source_id: id.clone(),
        title: clip(&s("title"), 300),
        author: if center.is_empty() { "NASA".into() } else { format!("NASA {center}") },
        year: s("date_created").get(..4).and_then(|y| y.parse().ok()).unwrap_or(0),
        artwork: preview,
        description: clip(&s("description"), 4000),
        license: "Public domain".into(),
        license_url: "https://www.nasa.gov/nasa-brand-center/images-and-media/".into(),
        page_url: format!("https://images.nasa.gov/details/{}", percent_encode(&id)),
        ..Default::default()
    })
}

pub fn parse_search(v: &Json) -> (Vec<DVideo>, usize) {
    let total = v.pointer("/collection/metadata/total_hits").and_then(|t| t.as_u64()).unwrap_or(0) as usize;
    let list = v
        .pointer("/collection/items")
        .and_then(|i| i.as_array())
        .into_iter()
        .flatten()
        .filter_map(parse_item)
        .filter(|d| !d.title.is_empty())
        .collect();
    (list, total)
}

pub async fn browse(q: &Query) -> Result<Page, AppError> {
    let v = get_json(&search_url(q)).await?;
    let (videos, total) = parse_search(&v);
    Ok(Page {
        source: "nasa".into(),
        view: if q.query.trim().is_empty() { q.view_or(VIEWS).into() } else { String::new() },
        has_more: q.offset() + q.limit() < total.min(10_000),
        videos,
    })
}

/// From a `collection.json` list: the MP4 to play and the subtitles.
pub fn pick_files(files: &[String]) -> (Option<String>, Option<String>) {
    let find = |suffix: &str| files.iter().find(|f| f.ends_with(suffix)).map(|f| https(f));
    let video = find("~large.mp4")
        .or_else(|| find("~medium.mp4"))
        .or_else(|| find("~mobile.mp4"))
        .or_else(|| find("~small.mp4"))
        .or_else(|| find("~orig.mp4"))
        .or_else(|| files.iter().find(|f| f.ends_with(".mp4")).map(|f| https(f)))
        .and_then(|u| safe_https(&u));
    let captions = files.iter().find(|f| f.ends_with(".srt") || f.ends_with(".vtt")).map(|f| https(f)).and_then(|u| safe_https(&u));
    (video, captions)
}

pub async fn detail(id: &str, known: Option<&DVideo>) -> Result<DVideo, AppError> {
    if !valid_id(id) {
        return Err(AppError::BadRequest("unknown video".into()));
    }
    let mut out = match known {
        Some(k) => k.clone(),
        None => {
            let v = get_json(&format!("{API}/search?media_type=video&nasa_id={}", percent_encode(id))).await?;
            parse_search(&v).0.into_iter().find(|d| d.source_id == id).ok_or_else(|| AppError::NotFound("video not found".into()))?
        }
    };
    let list = get_json(&format!("{}/collection.json", asset_base(id))).await?;
    let files: Vec<String> = list.as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect();
    let (video, captions) = pick_files(&files);
    out.stream_url = video.ok_or_else(|| AppError::NotFound("this video has no file the player can open".into()))?;
    out.captions_url = captions.unwrap_or_default();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn files_prefer_a_light_rendition_and_https() {
        let files: Vec<String> = [
            "http://images-assets.nasa.gov/video/A B/A B~orig.mp4",
            "http://images-assets.nasa.gov/video/A B/A B~medium.mp4",
            "http://images-assets.nasa.gov/video/A B/A B.srt",
            "http://images-assets.nasa.gov/video/A B/metadata.json",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let (v, c) = pick_files(&files);
        assert_eq!(v.as_deref(), Some("https://images-assets.nasa.gov/video/A%20B/A%20B~medium.mp4"));
        assert_eq!(c.as_deref(), Some("https://images-assets.nasa.gov/video/A%20B/A%20B.srt"));
        assert_eq!(pick_files(&[]).0, None);
    }

    #[test]
    fn search_items_become_videos() {
        let v = json!({ "collection": { "metadata": { "total_hits": 223 }, "items": [ {
            "data": [ { "nasa_id": "NDTV000908_Apollo", "title": "Apollo Digest", "center": "AFRC",
                        "date_created": "2021-01-30T00:00:00Z", "description": "Spacecraft" } ],
            "links": [ { "href": "https://images-assets.nasa.gov/video/NDTV000908_Apollo/x~thumb.jpg", "rel": "preview" } ]
        } ] } });
        let (list, total) = parse_search(&v);
        assert_eq!(total, 223);
        let d = &list[0];
        assert_eq!((d.id.as_str(), d.author.as_str(), d.year), ("nasa:NDTV000908_Apollo", "NASA AFRC", 2021));
        assert_eq!(d.license, "Public domain");
        assert!(d.artwork.ends_with("~thumb.jpg"));
        assert!(valid_id("NDTV000908_Apollo_Digest_Series_Spacecraft for Apollo"));
        assert!(!valid_id("../x"));
        assert!(search_url(&Query { view: "mars".into(), offset: 48, limit: 24, ..Default::default() }).contains("q=mars&page_size=24&page=3"));
    }
}
