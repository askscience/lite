//! Wikimedia Commons (https://commons.wikimedia.org): freely licensed videos.
//!
//! No key. The MediaWiki API searches the File namespace for videos
//! (`filetype:video`) and returns, per file, a still (`thumburl`), the
//! licence and the author (`extmetadata`) and the WebM transcodes Wikimedia
//! makes of every video (`videoinfo` derivatives). The player opens a VP9
//! transcode up to 720 lines, so even a Theora original (which the engine
//! does not decode) plays.

use serde_json::Value as Json;

use lite_compat::errors::AppError;
use lite_compat::services::percent_encode;

use super::{clip, get_json, license_name, safe_https, strip_html, DVideo, Page, Query};

pub const API: &str = "https://commons.wikimedia.org/w/api.php";

pub const VIEWS: &[&str] = &["nature", "space", "history", "animals", "science", "cities"];

/// The search words of a view.
fn view_words(view: &str) -> &'static str {
    match view {
        "space" => "space OR planet OR astronaut",
        "history" => "history OR historical OR archive",
        "animals" => "animal OR wildlife OR bird",
        "science" => "science OR experiment OR physics",
        "cities" => "city OR street OR timelapse",
        _ => "nature OR landscape OR forest",
    }
}

const PROPS: &str = "prop=imageinfo%7Cvideoinfo&iiprop=url%7Csize%7Cmime%7Cextmetadata&iiurlwidth=480\
    &iiextmetadatafilter=LicenseShortName%7CLicenseUrl%7CArtist%7CObjectName%7CImageDescription%7CDateTimeOriginal\
    &viprop=derivatives";

pub fn search_url(q: &Query) -> String {
    let words = q.query.trim();
    let terms = if words.is_empty() { view_words(q.view_or(VIEWS)).to_string() } else { clip(words, 200) };
    format!(
        "{API}?action=query&format=json&formatversion=2&generator=search&gsrnamespace=6&gsrsearch={}&gsrlimit={}&gsroffset={}&{PROPS}",
        percent_encode(&format!("filetype:video {terms}")),
        q.limit(),
        q.offset()
    )
}

pub fn detail_url(pageid: &str) -> String {
    format!("{API}?action=query&format=json&formatversion=2&pageids={pageid}&{PROPS}")
}

fn meta(ii: &Json, key: &str) -> String {
    ii.pointer(&format!("/extmetadata/{key}/value")).and_then(|v| v.as_str()).map(strip_html).unwrap_or_default()
}

/// The transcode the player opens: VP9 WebM, the tallest up to 720 lines,
/// else the shortest above; the original when it is a WebM and there are none.
pub fn pick_stream(page: &Json) -> Option<String> {
    let derivs = page.pointer("/videoinfo/0/derivatives").and_then(|d| d.as_array()).cloned().unwrap_or_default();
    let mut options: Vec<(i64, String)> = derivs
        .iter()
        .filter_map(|d| {
            let ty = d.get("type").and_then(|t| t.as_str()).unwrap_or("");
            let src = d.get("src").and_then(|t| t.as_str()).unwrap_or("");
            if !ty.starts_with("video/webm") || !(ty.contains("vp9") || ty.contains("vp8")) {
                return None;
            }
            let key = d.get("transcodekey").and_then(|t| t.as_str()).unwrap_or("");
            let lines: i64 = key.split('p').next().and_then(|n| n.parse().ok()).unwrap_or(0);
            safe_https(src).map(|u| (lines, u))
        })
        .collect();
    options.sort_by_key(|(l, _)| *l);
    if let Some((_, u)) = options.iter().rev().find(|(l, _)| *l > 0 && *l <= 720) {
        return Some(u.clone());
    }
    if let Some((_, u)) = options.first() {
        return Some(u.clone());
    }
    let ii = page.pointer("/imageinfo/0")?;
    let mime = ii.get("mime").and_then(|m| m.as_str()).unwrap_or("");
    let url = ii.get("url").and_then(|m| m.as_str()).unwrap_or("");
    (mime == "video/webm").then(|| safe_https(url)).flatten()
}

pub fn parse_page(page: &Json) -> Option<DVideo> {
    let pageid = page.get("pageid").and_then(|p| p.as_i64())?;
    let ii = page.pointer("/imageinfo/0")?;
    let title = {
        let name = meta(ii, "ObjectName");
        if name.is_empty() {
            let t = page.get("title").and_then(|t| t.as_str()).unwrap_or("");
            let t = t.strip_prefix("File:").unwrap_or(t);
            t.rsplit_once('.').map(|(a, _)| a).unwrap_or(t).to_string()
        } else {
            name
        }
    };
    let license_url = meta(ii, "LicenseUrl");
    let mut license = meta(ii, "LicenseShortName");
    if license.is_empty() {
        license = license_name(&license_url).unwrap_or_default();
    }
    let date = meta(ii, "DateTimeOriginal");
    let year = date
        .split(|c: char| !c.is_ascii_digit())
        .find(|p| p.len() == 4)
        .and_then(|y| y.parse::<i64>().ok())
        .filter(|y| (1880..=2100).contains(y))
        .unwrap_or(0);
    let duration = ii.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0) as i64;
    let page_url = ii.get("descriptionurl").and_then(|d| d.as_str()).map(str::to_string).unwrap_or_else(|| {
        format!("https://commons.wikimedia.org/?curid={pageid}")
    });
    Some(DVideo {
        id: format!("commons:{pageid}"),
        source: "commons".into(),
        source_id: pageid.to_string(),
        title: clip(&title, 300),
        author: clip(&meta(ii, "Artist"), 200),
        year,
        duration_s: duration,
        artwork: ii.get("thumburl").and_then(|t| t.as_str()).and_then(safe_https).unwrap_or_default(),
        description: clip(&meta(ii, "ImageDescription"), 4000),
        license,
        license_url,
        page_url,
        stream_url: pick_stream(page).unwrap_or_default(),
        captions_url: String::new(),
        kind: "video".into(),
        ..Default::default()
    })
}

pub fn parse_search(v: &Json) -> Vec<DVideo> {
    let mut pages: Vec<Json> = v.pointer("/query/pages").and_then(|p| p.as_array()).cloned().unwrap_or_default();
    // The generator's own order is the search ranking.
    pages.sort_by_key(|p| p.get("index").and_then(|i| i.as_i64()).unwrap_or(i64::MAX));
    pages.iter().filter_map(parse_page).filter(|d| !d.stream_url.is_empty()).collect()
}

pub async fn browse(q: &Query) -> Result<Page, AppError> {
    let v = get_json(&search_url(q)).await?;
    let videos = parse_search(&v);
    Ok(Page {
        source: "commons".into(),
        view: if q.query.trim().is_empty() { q.view_or(VIEWS).into() } else { String::new() },
        has_more: v.get("continue").is_some(),
        videos,
    })
}

pub async fn detail(pageid: &str) -> Result<DVideo, AppError> {
    if pageid.is_empty() || !pageid.chars().all(|c| c.is_ascii_digit()) {
        return Err(AppError::BadRequest("unknown file".into()));
    }
    let v = get_json(&detail_url(pageid)).await?;
    let page = v.pointer("/query/pages/0").ok_or_else(|| AppError::NotFound("file not found".into()))?;
    parse_page(page).ok_or_else(|| AppError::NotFound("file not found".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page() -> Json {
        json!({
            "pageid": 29005095, "index": 2, "title": "File:Alice in Wonderland (1903).ogv",
            "imageinfo": [{
                "mime": "video/ogg", "url": "https://upload.wikimedia.org/a.ogv", "duration": 596.4,
                "thumburl": "https://upload.wikimedia.org/thumb/a.jpg",
                "descriptionurl": "https://commons.wikimedia.org/wiki/File:Alice.ogv",
                "extmetadata": {
                    "LicenseShortName": { "value": "Public domain" },
                    "Artist": { "value": "<a href=\"x\">Cecil Hepworth</a>" },
                    "DateTimeOriginal": { "value": "1903" }
                }
            }],
            "videoinfo": [{ "derivatives": [
                { "type": "video/webm; codecs=\"vp9, opus\"", "transcodekey": "240p.vp9.webm", "src": "https://upload.wikimedia.org/a.240p.vp9.webm" },
                { "type": "video/quicktime; codecs=\"mp4v\"", "transcodekey": "360p.mpeg4.mov", "src": "https://upload.wikimedia.org/a.mov" },
                { "type": "video/webm; codecs=\"vp9, opus\"", "transcodekey": "480p.vp9.webm", "src": "https://upload.wikimedia.org/a.480p.vp9.webm" },
                { "type": "video/webm; codecs=\"vp9, opus\"", "transcodekey": "1080p.vp9.webm", "src": "https://upload.wikimedia.org/a.1080p.vp9.webm" }
            ] }]
        })
    }

    #[test]
    fn a_file_becomes_a_video_with_a_vp9_stream() {
        let d = parse_page(&page()).unwrap();
        assert_eq!(d.id, "commons:29005095");
        assert_eq!(d.title, "Alice in Wonderland (1903)");
        assert_eq!(d.stream_url, "https://upload.wikimedia.org/a.480p.vp9.webm");
        assert_eq!((d.author.as_str(), d.year, d.duration_s), ("Cecil Hepworth", 1903, 596));
        assert_eq!(d.license, "Public domain");
    }

    #[test]
    fn a_theora_original_without_transcodes_is_left_out() {
        let mut p = page();
        p["videoinfo"] = json!([{ "derivatives": [] }]);
        assert!(parse_page(&p).unwrap().stream_url.is_empty());
        assert!(parse_search(&json!({ "query": { "pages": [p] } })).is_empty());
    }

    #[test]
    fn urls_search_the_file_namespace_for_videos() {
        let u = search_url(&Query { view: "space".into(), offset: 24, ..Default::default() });
        assert!(u.contains("gsrsearch=filetype%3Avideo%20space") && u.contains("gsroffset=24"), "{u}");
        assert!(detail_url("12").contains("pageids=12"));
    }
}
