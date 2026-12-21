//! The Internet Archive (https://archive.org): the Live Music Archive
//! (`etree`, concerts by trade-friendly bands), 78 rpm records
//! (`georgeblood`), netlabels and community audio.
//!
//! No key. `advancedsearch.php` lists items (small pages, only the fields we
//! read), `/metadata/{identifier}` lists an item's files; MP3 derivatives
//! play (Ogg when there is no MP3). The licence is the item's `licenseurl`:
//! a Creative Commons or public-domain item may be downloaded, unless it is
//! in a stream-only collection (the Grateful Dead soundboards are).

use serde_json::Value as Json;

use lite_compat::errors::AppError;
use lite_compat::services::percent_encode;

use super::{get_json, DCollection, DTrack, Page, Query};

pub const BASE: &str = "https://archive.org";

/// Items a search lists at most.
const PAGE: usize = 24;
/// Tracks an item lists at most.
const MAX_TRACKS: usize = 300;

/// Archive identifiers: letters, digits, `.`, `-`, `_`.
pub fn valid_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && !s.starts_with('.')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
}

/// The search clause of a collection name.
pub fn collection_clause(name: &str) -> Option<&'static str> {
    Some(match name {
        "live" => "collection:etree AND mediatype:etree",
        "78rpm" => "collection:georgeblood AND mediatype:audio",
        "netlabels" => "collection:netlabels AND mediatype:audio",
        "audio" => "collection:opensource_audio AND mediatype:audio",
        _ => return None,
    })
}

/// Words a user typed, safe inside a Lucene clause.
pub fn clean_words(q: &str) -> Vec<String> {
    q.split_whitespace()
        .map(|w| w.chars().filter(|c| c.is_alphanumeric() || *c == '\'' || *c == '-' || *c == '.').collect::<String>())
        .map(|w| w.trim_matches(['-', '.']).to_string())
        .filter(|w| !w.is_empty() && !["AND", "OR", "NOT", "TO"].contains(&w.as_str()))
        .take(8)
        .collect()
}

/// The search expression (pure, for tests). `lang` adds the language filter
/// suggestions use; the caller retries without it when nothing comes back.
pub fn search_expr(q: &Query, lang: Option<(&str, &str, &str)>) -> String {
    let collection = q.collection.as_deref().filter(|c| collection_clause(c).is_some()).unwrap_or("live");
    let mut expr = format!("({})", collection_clause(collection).unwrap_or("mediatype:audio"));
    let words = clean_words(&q.query);
    if !words.is_empty() {
        let joined = words.join(" AND ");
        expr.push_str(&format!(" AND (creator:({joined}) OR title:({joined}))"));
    }
    if let Some(g) = q.genre {
        let term = match g {
            "hiphop" => "hip hop",
            "lofi" => "lo-fi",
            other => other,
        };
        expr.push_str(&format!(" AND subject:(\"{term}\")"));
    }
    if let Some((_, iso3, english)) = lang {
        expr.push_str(&format!(" AND language:({iso3} OR {english})"));
    }
    expr
}

/// One page of `limit` results; `page` counts from 1.
pub fn search_url(expr: &str, limit: usize, page: usize) -> String {
    let fields = ["identifier", "title", "creator", "date", "licenseurl", "collection"]
        .iter()
        .map(|f| format!("&fl%5B%5D={f}"))
        .collect::<String>();
    format!(
        "{BASE}/advancedsearch.php?q={}{fields}&sort%5B%5D=downloads+desc&rows={}&page={}&output=json",
        percent_encode(expr),
        limit.clamp(1, PAGE),
        page.max(1)
    )
}

fn text(v: Option<&Json>) -> String {
    match v {
        Some(Json::String(s)) => s.trim().to_string(),
        Some(Json::Array(a)) => a.iter().filter_map(|x| x.as_str()).map(str::trim).collect::<Vec<_>>().join(", "),
        Some(Json::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn list(v: Option<&Json>) -> Vec<String> {
    match v {
        Some(Json::String(s)) => vec![s.clone()],
        Some(Json::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

fn artwork(ident: &str) -> String {
    format!("{BASE}/services/img/{ident}")
}

fn item_page(ident: &str) -> String {
    format!("{BASE}/details/{ident}")
}

/// A search answer's items.
pub fn parse_search(v: &Json) -> Vec<DCollection> {
    let docs = v.pointer("/response/docs").and_then(|d| d.as_array()).cloned().unwrap_or_default();
    docs.iter()
        .filter_map(|d| {
            let ident = text(d.get("identifier"));
            if !valid_identifier(&ident) {
                return None;
            }
            let license_url = text(d.get("licenseurl"));
            Some(DCollection {
                id: format!("archive:i:{ident}"),
                source: "archive".into(),
                title: text(d.get("title")),
                artist: text(d.get("creator")),
                year: text(d.get("date")).chars().take(4).collect(),
                artwork: artwork(&ident),
                tracks: 0,
                license: super::license_name(&license_url).unwrap_or_default(),
                license_url: if super::license_name(&license_url).is_some() { license_url } else { String::new() },
                page_url: item_page(&ident),
            })
        })
        .collect()
}

/// "06:21", "1:02:03" or "381.1" → seconds.
pub fn parse_length(s: &str) -> i64 {
    let s = s.trim();
    if s.contains(':') {
        s.split(':').try_fold(0i64, |acc, p| p.trim().parse::<f64>().ok().map(|n| acc * 60 + n as i64)).unwrap_or(0)
    } else {
        s.parse::<f64>().map(|n| n.round() as i64).unwrap_or(0)
    }
}

/// How much we like a format, best first; `None` for formats we skip.
fn format_rank(format: &str) -> Option<u8> {
    Some(match format {
        "VBR MP3" => 0,
        "MP3" | "256Kbps MP3" | "320Kbps MP3" => 1,
        "128Kbps MP3" => 2,
        "64Kbps MP3" => 3,
        "Ogg Vorbis" => 4,
        _ => return None,
    })
}

/// The base a derivative shares with its siblings: `t01.mp3`, `t01_64kb.mp3`
/// and `t01.ogg` are one track.
fn base_name(name: &str) -> String {
    let stem = name.rsplit_once('.').map(|(a, _)| a).unwrap_or(name);
    stem.trim_end_matches("_64kb").trim_end_matches("_vbr").trim_end_matches("_128kb").to_string()
}

fn track_title(name: &str) -> String {
    let stem = base_name(name.rsplit('/').next().unwrap_or(name));
    stem.replace('_', " ").trim().to_string()
}

/// An item's metadata → the item and its playable tracks.
pub fn parse_item(v: &Json) -> Option<(DCollection, Vec<DTrack>)> {
    if v.get("is_dark").and_then(|x| x.as_bool()) == Some(true) {
        return None;
    }
    let meta = v.get("metadata")?;
    let ident = text(meta.get("identifier"));
    if !valid_identifier(&ident) {
        return None;
    }
    let collections = list(meta.get("collection"));
    let stream_only = collections.iter().any(|c| c == "stream_only");
    let license_url = text(meta.get("licenseurl"));
    let license = super::license_name(&license_url).unwrap_or_default();
    let license_url = if license.is_empty() { String::new() } else { license_url };
    let downloadable = !license.is_empty() && !stream_only;
    let album = text(meta.get("title"));
    let creator = text(meta.get("creator"));
    let genre = list(meta.get("subject")).into_iter().next().unwrap_or_default();

    // The best playable file of each base name, in file order.
    let files = v.get("files").and_then(|f| f.as_array()).cloned().unwrap_or_default();
    let mut best: Vec<(String, u8, Json)> = Vec::new();
    for f in &files {
        let name = text(f.get("name"));
        let Some(rank) = format_rank(&text(f.get("format"))) else { continue };
        if name.is_empty() || name.contains("..") || text(f.get("private")) == "true" {
            continue;
        }
        let base = base_name(&name);
        match best.iter_mut().find(|(b, _, _)| *b == base) {
            Some(slot) if rank < slot.1 => *slot = (base, rank, f.clone()),
            Some(_) => {}
            None => best.push((base, rank, f.clone())),
        }
    }
    let mut tracks: Vec<DTrack> = best
        .into_iter()
        .map(|(_, rank, f)| {
            let name = text(f.get("name"));
            let title = Some(text(f.get("title"))).filter(|t| !t.is_empty()).unwrap_or_else(|| track_title(&name));
            let artist = Some(text(f.get("creator")).trim().to_string())
                .filter(|a| !a.is_empty())
                .or_else(|| Some(text(f.get("artist"))).filter(|a| !a.is_empty()))
                .unwrap_or_else(|| creator.clone());
            let track_no = text(f.get("track")).split('/').next().and_then(|n| n.trim().parse::<i64>().ok()).unwrap_or(0);
            let url = format!("{BASE}/download/{ident}/{}", encode_path(&name));
            DTrack {
                id: format!("archive:t:{ident}/{name}"),
                source: "archive".into(),
                source_id: format!("{ident}/{name}"),
                title,
                artist,
                artist_id: String::new(),
                album: album.clone(),
                genre: genre.clone(),
                track_no,
                duration_s: parse_length(&text(f.get("length"))),
                artwork: artwork(&ident),
                license: license.clone(),
                license_url: license_url.clone(),
                page_url: item_page(&ident),
                stream_url: url.clone(),
                downloadable,
                download_url: if downloadable { url } else { String::new() },
                ext: if rank == 4 { "ogg".into() } else { "mp3".into() },
            }
        })
        .collect();
    // Track numbers when every file has one, else the file order.
    if !tracks.is_empty() && tracks.iter().all(|t| t.track_no > 0) {
        tracks.sort_by_key(|t| t.track_no);
    }
    tracks.truncate(MAX_TRACKS);
    let info = DCollection {
        id: format!("archive:i:{ident}"),
        source: "archive".into(),
        title: album,
        artist: creator,
        year: text(meta.get("date")).chars().take(4).collect(),
        artwork: artwork(&ident),
        tracks: tracks.len() as i64,
        license,
        license_url,
        page_url: item_page(&ident),
    };
    Some((info, tracks))
}

/// Each path segment percent-encoded, the slashes kept.
fn encode_path(name: &str) -> String {
    name.split('/').map(percent_encode).collect::<Vec<_>>().join("/")
}

pub async fn browse(q: &Query) -> Result<Page, AppError> {
    let limit = q.limit().min(PAGE);
    let page = q.offset() / limit + 1;
    // Suggestions (no words typed) follow the desktop language where the
    // collection records one; nothing found falls back to every language.
    let lang = super::language(&q.lang).filter(|_| {
        q.query.trim().is_empty() && !matches!(q.collection.as_deref(), None | Some("live")) && !q.lang.starts_with("en")
    });
    let mut items = Vec::new();
    if lang.is_some() {
        items = parse_search(&get_json(&search_url(&search_expr(q, lang), limit, page)).await?);
    }
    if items.is_empty() {
        items = parse_search(&get_json(&search_url(&search_expr(q, None), limit, page)).await?);
    }
    Ok(Page { source: "archive".into(), tracks: Vec::new(), collections: items })
}

pub async fn item(ident: &str) -> Result<(DCollection, Vec<DTrack>), AppError> {
    if !valid_identifier(ident) {
        return Err(AppError::BadRequest("bad Archive identifier".into()));
    }
    let v = get_json(&format!("{BASE}/metadata/{ident}")).await?;
    let (info, tracks) = parse_item(&v).ok_or_else(|| AppError::NotFound("that Archive item is not available".into()))?;
    if tracks.is_empty() {
        return Err(AppError::NotFound("that Archive item has no playable audio".into()));
    }
    Ok((info, tracks))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item_json(collection: Json, license: Option<&str>) -> Json {
        json!({
            "metadata": {
                "identifier": "gd77-05-08.sbd.hicks", "title": "Grateful Dead Live at Barton Hall",
                "creator": "Grateful Dead", "date": "1977-05-08", "collection": collection,
                "licenseurl": license, "subject": ["Live concert"]
            },
            "files": [
                { "name": "d1t02.mp3", "format": "VBR MP3", "title": "Loser", "length": "08:52", "track": "2" },
                { "name": "d1t01.ogg", "format": "Ogg Vorbis", "length": "381.1" },
                { "name": "d1t01.mp3", "format": "VBR MP3", "title": "Minglewood Blues", "length": "06:21", "track": "1" },
                { "name": "d1t01_64kb.mp3", "format": "64Kbps MP3", "length": "06:21", "track": "1" },
                { "name": "d1t01.shn", "format": "Shorten" },
                { "name": "secret.mp3", "format": "VBR MP3", "private": "true" },
                { "name": "cover.png", "format": "PNG" }
            ]
        })
    }

    #[test]
    fn items_list_one_file_per_track_in_order() {
        let (info, tracks) = parse_item(&item_json(json!(["GratefulDead", "etree", "stream_only"]), None)).unwrap();
        assert_eq!(info.id, "archive:i:gd77-05-08.sbd.hicks");
        assert_eq!(info.year, "1977");
        assert_eq!(tracks.len(), 2, "{tracks:?}");
        assert_eq!(tracks[0].title, "Minglewood Blues");
        assert_eq!(tracks[0].track_no, 1);
        assert_eq!(tracks[0].duration_s, 381);
        assert_eq!(tracks[0].artist, "Grateful Dead");
        assert_eq!(tracks[0].stream_url, "https://archive.org/download/gd77-05-08.sbd.hicks/d1t01.mp3");
        assert_eq!(tracks[0].id, "archive:t:gd77-05-08.sbd.hicks/d1t01.mp3");
        assert_eq!(tracks[1].title, "Loser");
        assert!(!tracks[0].downloadable, "no licence: streaming only");
        assert_eq!(tracks[0].artwork, "https://archive.org/services/img/gd77-05-08.sbd.hicks");
    }

    #[test]
    fn licence_and_stream_only_decide_downloads() {
        let cc = Some("http://creativecommons.org/licenses/by-nc-sa/3.0/");
        let (info, tracks) = parse_item(&item_json(json!("netlabels"), cc)).unwrap();
        assert_eq!(info.license, "CC BY-NC-SA 3.0");
        assert!(tracks[0].downloadable);
        assert!(super::super::may_download(&tracks[0]));
        let (_, tracks) = parse_item(&item_json(json!(["etree", "stream_only"]), cc)).unwrap();
        assert!(!tracks[0].downloadable, "stream-only collections stay streaming only");
        let (_, tracks) = parse_item(&item_json(json!("etree"), Some("https://example.com/terms"))).unwrap();
        assert!(!tracks[0].downloadable);
        assert_eq!(tracks[0].license, "");
        assert!(parse_item(&json!({"is_dark": true, "metadata": {"identifier": "x"}})).is_none());
    }

    #[test]
    fn searches_are_built_safely_and_parsed() {
        let q = Query { query: "Grateful Dead\" OR *:*".into(), collection: Some("live".into()), ..Default::default() };
        let e = search_expr(&q, None);
        assert_eq!(e, "(collection:etree AND mediatype:etree) AND (creator:(Grateful AND Dead) OR title:(Grateful AND Dead))");
        let q = Query { genre: Some("jazz"), collection: Some("netlabels".into()), ..Default::default() };
        assert_eq!(
            search_expr(&q, super::super::language("it")),
            "(collection:netlabels AND mediatype:audio) AND subject:(\"jazz\") AND language:(ita OR Italian)"
        );
        let q = Query { collection: Some("bogus".into()), ..Default::default() };
        assert!(search_expr(&q, None).starts_with("(collection:etree"));
        let url = search_url("collection:etree", 100, 1);
        assert!(url.starts_with("https://archive.org/advancedsearch.php?q=collection%3Aetree"));
        assert!(url.contains("&rows=24&page=1&"));
        assert!(search_url("collection:etree", 24, 3).contains("&rows=24&page=3&"));

        let items = parse_search(&json!({"response": {"docs": [
            {"identifier": "DWK123", "title": "Curses From Past Times", "creator": "ProleteR",
             "licenseurl": "http://creativecommons.org/licenses/by-nc-nd/3.0/", "date": "2009-01-01T00:00:00Z"},
            {"identifier": "bad id"},
            {"identifier": "multi", "creator": ["A", "B"], "title": "T"}
        ]}}));
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].license, "CC BY-NC-ND 3.0");
        assert_eq!(items[0].year, "2009");
        assert_eq!(items[1].artist, "A, B");
        assert_eq!(parse_length("1:02:03"), 3723);
        assert_eq!(parse_length("bogus"), 0);
    }

    #[test]
    #[ignore = "live: reaches archive.org"]
    fn live_concerts() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let q = Query { query: "Grateful Dead".into(), collection: Some("live".into()), limit: 3, ..Default::default() };
            let page = browse(&q).await.unwrap();
            assert!(!page.collections.is_empty());
            let ident = page.collections[0].id.trim_start_matches("archive:i:").to_string();
            let (_, tracks) = item(&ident).await.unwrap();
            assert!(!tracks.is_empty());
            assert!(tracks[0].stream_url.starts_with("https://archive.org/download/"));
        });
    }
}
