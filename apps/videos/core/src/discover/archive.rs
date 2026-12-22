//! The Internet Archive (https://archive.org): public-domain feature films,
//! cartoons, the Prelinger archive of ephemeral films, classic TV, silent
//! films, science fiction and comedy.
//!
//! No key. `advancedsearch.php` lists items (small pages, only the fields we
//! read); `/metadata/{identifier}` lists an item's files, of which the
//! H.264 MP4 derivative plays (the Archive makes one for every film; WebM
//! when there is none).

use serde_json::Value as Json;

use lite_compat::errors::AppError;
use lite_compat::services::percent_encode;

use super::{clip, get_json, license_name, strip_html, DVideo, Page, Query};

pub const BASE: &str = "https://archive.org";

pub const VIEWS: &[&str] = &["films", "animation", "documentary", "tv", "silent", "scifi", "comedy"];

/// Items a search lists at most.
const PAGE: usize = 24;

pub fn valid_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && !s.starts_with('.')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
}

/// The search clause of a view.
pub fn view_clause(view: &str) -> &'static str {
    match view {
        "animation" => "collection:animationandcartoons",
        "documentary" => "collection:prelinger",
        "tv" => "collection:classic_tv",
        "silent" => "collection:silent_films",
        "scifi" => "collection:SciFi_Horror",
        "comedy" => "collection:Comedy_Films",
        _ => "collection:feature_films",
    }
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

/// The search expression (pure, for tests). A search looks in every film
/// collection the window offers; a view lists one.
/// Items with a derivative the player takes (some list no video file at
/// all: taken down, or only a torrent), that declare a public-domain or
/// Creative Commons licence (uploads without one may not be free to share),
/// and are not adult films (the collections hold old sexploitation reels).
const PLAYABLE: &str = "format:(h.264 OR \"h.264 IA\" OR MPEG4) \
    AND licenseurl:(*publicdomain* OR *creativecommons*) \
    AND NOT subject:(sex OR sexploitation OR nudity OR nudist OR erotic OR erotica OR adult OR porn) \
    AND NOT title:(sex OR nudist OR porno)";

pub fn search_expr(q: &Query) -> String {
    let words = clean_words(&q.query);
    if words.is_empty() {
        return format!("{} AND mediatype:movies AND {PLAYABLE}", view_clause(q.view_or(VIEWS)));
    }
    let joined = words.join(" AND ");
    let collections: Vec<&str> = VIEWS.iter().map(|v| view_clause(v)).collect();
    format!("({}) AND mediatype:movies AND {PLAYABLE} AND (title:({joined}) OR creator:({joined}) OR subject:({joined}))", collections.join(" OR "))
}

pub fn search_url(expr: &str, limit: usize, page: usize) -> String {
    let fields = ["identifier", "title", "creator", "year", "date", "licenseurl"]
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

fn year_of(doc: &Json) -> i64 {
    let y = text(doc.get("year"));
    let d = if y.is_empty() { text(doc.get("date")) } else { y };
    d.get(..4).and_then(|s| s.parse::<i64>().ok()).filter(|y| (1880..=2100).contains(y)).unwrap_or(0)
}

fn artwork(ident: &str) -> String {
    format!("{BASE}/services/img/{ident}")
}

fn base_video(ident: &str, doc: &Json) -> DVideo {
    let license_url = text(doc.get("licenseurl"));
    DVideo {
        id: format!("archive:{ident}"),
        source: "archive".into(),
        source_id: ident.into(),
        title: clip(&text(doc.get("title")), 300),
        author: clip(&text(doc.get("creator")), 200),
        year: year_of(doc),
        artwork: artwork(ident),
        license: license_name(&license_url).unwrap_or_default(),
        license_url,
        page_url: format!("{BASE}/details/{ident}"),
        ..Default::default()
    }
}

pub fn parse_search(v: &Json) -> (Vec<DVideo>, usize) {
    let total = v.pointer("/response/numFound").and_then(|n| n.as_u64()).unwrap_or(0) as usize;
    let docs = v.pointer("/response/docs").and_then(|d| d.as_array()).cloned().unwrap_or_default();
    let videos = docs
        .iter()
        .filter_map(|d| {
            let ident = text(d.get("identifier"));
            valid_identifier(&ident).then(|| base_video(&ident, d))
        })
        .filter(|v| !v.title.is_empty())
        .collect();
    (videos, total)
}

pub async fn browse(q: &Query) -> Result<Page, AppError> {
    let limit = q.limit().min(PAGE);
    let page = q.offset() / limit + 1;
    let v = get_json(&search_url(&search_expr(q), limit, page)).await?;
    let (videos, total) = parse_search(&v);
    Ok(Page {
        source: "archive".into(),
        view: if q.query.trim().is_empty() { q.view_or(VIEWS).into() } else { String::new() },
        has_more: page * limit < total,
        videos,
    })
}

/// "1:23:45", "83:12" or seconds as text → seconds.
pub fn length_seconds(s: &str) -> i64 {
    let s = s.trim();
    if s.contains(':') {
        s.split(':').fold(0.0_f64, |acc, part| acc * 60.0 + part.trim().parse::<f64>().unwrap_or(0.0)) as i64
    } else {
        s.parse::<f64>().unwrap_or(0.0) as i64
    }
}

/// The file the player opens: the tallest H.264 MP4 up to 1080 lines (the
/// longest wins a tie, so the film beats its trailer), WebM otherwise.
pub fn pick_file(files: &[Json]) -> Option<(String, i64)> {
    let mut best: Option<(i64, i64, i64, String)> = None;
    for f in files {
        let name = text(f.get("name"));
        let format = text(f.get("format")).to_ascii_lowercase();
        let lower = name.to_ascii_lowercase();
        let rank = if (format.contains("h.264") || format.contains("mpeg4")) && lower.ends_with(".mp4") {
            2
        } else if lower.ends_with(".webm") {
            1
        } else {
            continue;
        };
        let height = text(f.get("height")).parse::<i64>().unwrap_or(0);
        if height > 1080 {
            continue;
        }
        let len = length_seconds(&text(f.get("length")));
        let key = (rank, len / 60, height);
        if best.as_ref().is_none_or(|(r, l, h, _)| key > (*r, *l, *h)) {
            best = Some((key.0, key.1, key.2, name));
        }
    }
    let (_, _, _, name) = best?;
    let len = files
        .iter()
        .find(|f| text(f.get("name")) == name)
        .map(|f| length_seconds(&text(f.get("length"))))
        .unwrap_or(0);
    Some((name, len))
}

/// Path segments of a file name, each percent-encoded.
fn encode_path(name: &str) -> String {
    name.split('/').map(percent_encode).collect::<Vec<_>>().join("/")
}

pub fn parse_item(ident: &str, v: &Json) -> Option<DVideo> {
    let meta = v.get("metadata")?;
    let files = v.get("files").and_then(|f| f.as_array()).cloned().unwrap_or_default();
    let (name, len) = pick_file(&files)?;
    let mut out = base_video(ident, meta);
    out.description = clip(&strip_html(&text(meta.get("description"))), 4000);
    out.duration_s = len;
    out.stream_url = format!("{BASE}/download/{ident}/{}", encode_path(&name));
    Some(out)
}

pub async fn detail(ident: &str) -> Result<DVideo, AppError> {
    if !valid_identifier(ident) {
        return Err(AppError::BadRequest("unknown item".into()));
    }
    let v = get_json(&format!("{BASE}/metadata/{ident}")).await?;
    parse_item(ident, &v).ok_or_else(|| AppError::NotFound("this item has no video the player can open".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn views_and_searches_build_clauses() {
        let q = Query { view: "animation".into(), ..Default::default() };
        assert_eq!(search_expr(&q), format!("collection:animationandcartoons AND mediatype:movies AND {PLAYABLE}"));
        let q = Query { view: "bogus".into(), ..Default::default() };
        assert!(search_expr(&q).starts_with("collection:feature_films"));
        let q = Query { query: "night OR living (dead)".into(), ..Default::default() };
        let e = search_expr(&q);
        assert!(e.contains("title:(night AND living AND dead)"), "{e}");
        assert!(e.contains("collection:prelinger"), "{e}");
        assert!(search_url("x", 99, 2).contains("rows=24&page=2"));
    }

    #[test]
    fn the_film_beats_its_trailer_and_ogg() {
        let files = vec![
            json!({ "name": "film.ogv", "format": "Ogg Video", "length": "5000" }),
            json!({ "name": "trailer.mp4", "format": "h.264", "length": "120", "height": "480" }),
            json!({ "name": "film.mp4", "format": "h.264", "length": "1:23:00", "height": "480" }),
            json!({ "name": "film_4k.mp4", "format": "h.264", "length": "4980", "height": "2160" }),
        ];
        assert_eq!(pick_file(&files), Some(("film.mp4".into(), 4980)));
        assert_eq!(pick_file(&[json!({ "name": "a.ogv", "format": "Ogg Video" })]), None);
    }

    #[test]
    fn an_item_record_becomes_a_video() {
        let v = json!({
            "metadata": { "title": "Sex Madness", "creator": ["Dwain Esper"], "year": "1938",
                          "licenseurl": "http://creativecommons.org/licenses/publicdomain/", "description": "A <b>typical</b> film" },
            "files": [ { "name": "my film.mp4", "format": "h.264", "length": "3117.52", "height": "480" } ]
        });
        let d = parse_item("sex_madness", &v).unwrap();
        assert_eq!(d.id, "archive:sex_madness");
        assert_eq!(d.stream_url, "https://archive.org/download/sex_madness/my%20film.mp4");
        assert_eq!(d.duration_s, 3117);
        assert_eq!(d.year, 1938);
        assert_eq!(d.license, "Public domain");
        assert_eq!(d.description, "A typical film");
        assert_eq!(d.author, "Dwain Esper");
        let (list, total) = parse_search(&json!({ "response": { "numFound": 3, "docs": [
            { "identifier": "ok_one", "title": "One", "date": "1950-01-01T00:00:00Z" },
            { "identifier": "../bad", "title": "Bad" }
        ] } }));
        assert_eq!(total, 3);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].year, 1950);
    }
}
