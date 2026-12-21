//! Discover: free, legal streaming next to the library and the radio.
//!
//! Three sources, each with its own client:
//!
//! - **Audius** (`audius.rs`): artists publish their tracks there for anyone
//!   to stream. Public API, no key; `app_name` names the app.
//! - **Internet Archive** (`archive.rs`): the Live Music Archive (`etree`),
//!   78 rpm records (`georgeblood`), netlabels and community audio. Public
//!   API, no key; small pages and a descriptive User-Agent.
//! - **Jamendo** (`jamendo.rs`): Creative Commons music. Only with the
//!   user's own client ID (Music settings); none is shipped. The key goes to
//!   `api.jamendo.com` and nowhere else: stream and download URLs are built
//!   without it.
//!
//! Results are [`DTrack`]s and [`DCollection`]s with ids of the form
//! `<source>:<kind>:<source id>` (`audius:t:Q4WOa29`, `audius:p:DOPRl`,
//! `archive:i:<identifier>`, `archive:t:<identifier>/<file>`,
//! `jamendo:t:1532771`, `jamendo:a:145774`). Playing, queueing, starring or
//! keeping one in a playlist turns it into a `music_tracks` row
//! ([`store_tracks`]) so the queue, favourites, playlists and history take it
//! like a file. Downloads ([`download`]) ask the source again and only go
//! ahead when its licence allows it.

pub mod archive;
pub mod audius;
pub mod jamendo;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_text;

use crate::library::{self, Track, TrackFilter};
use crate::{paths, tags};

/* ── Sources ─────────────────────────────────────────────────── */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Audius,
    Archive,
    Jamendo,
}

impl Source {
    pub fn parse(s: &str) -> Option<Source> {
        match s.trim().to_ascii_lowercase().as_str() {
            "audius" => Some(Source::Audius),
            "archive" | "internet archive" | "internetarchive" | "ia" => Some(Source::Archive),
            "jamendo" => Some(Source::Jamendo),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Source::Audius => "audius",
            Source::Archive => "archive",
            Source::Jamendo => "jamendo",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Source::Audius => "Audius",
            Source::Archive => "Internet Archive",
            Source::Jamendo => "Jamendo",
        }
    }
}

/// One streamable track from a source.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DTrack {
    /// `<source>:t:<source id>`.
    pub id: String,
    pub source: String,
    pub source_id: String,
    pub title: String,
    pub artist: String,
    /// The artist's page as a discover id (`audius:u:<user>`,
    /// `jamendo:r:<artist>`), empty when the source has none (Archive).
    pub artist_id: String,
    pub album: String,
    pub genre: String,
    pub track_no: i64,
    pub duration_s: i64,
    pub artwork: String,
    /// The licence's short name, empty when the source gives none.
    pub license: String,
    pub license_url: String,
    pub page_url: String,
    pub stream_url: String,
    /// The licence and the source let the user keep a copy.
    pub downloadable: bool,
    /// Where a download comes from; never sent to the window.
    #[serde(skip)]
    pub download_url: String,
    #[serde(skip)]
    pub ext: String,
}

/// A group of tracks: an Archive item (a concert, an album), an Audius
/// playlist, a Jamendo album, or an artist's tracks on Audius or Jamendo.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DCollection {
    pub id: String,
    pub source: String,
    pub title: String,
    pub artist: String,
    pub year: String,
    pub artwork: String,
    pub tracks: i64,
    pub license: String,
    pub license_url: String,
    pub page_url: String,
}

/// A page of results.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Page {
    pub source: String,
    pub tracks: Vec<DTrack>,
    pub collections: Vec<DCollection>,
}

/// What a discover id names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ref {
    Track(Source, String),
    Collection(Source, String),
    /// An artist's page: their tracks, most played first.
    Artist(Source, String),
}

/// Parse `<source>:<t|p|a|i|u|r>:<id>` (`u` an Audius user, `r` a Jamendo
/// artist). An Archive track id is
/// `<identifier>/<file>` (identifiers never hold a `/`).
pub fn parse_id(id: &str) -> Option<Ref> {
    let mut parts = id.trim().splitn(3, ':');
    let source = Source::parse(parts.next()?)?;
    let kind = parts.next()?;
    let rest = parts.next()?.trim();
    if rest.is_empty() || rest.len() > 400 || rest.chars().any(|c| c.is_control()) {
        return None;
    }
    match (source, kind) {
        (Source::Audius, "t") | (Source::Jamendo, "t") if valid_plain_id(rest) => Some(Ref::Track(source, rest.into())),
        (Source::Audius, "p") | (Source::Jamendo, "a") if valid_plain_id(rest) => Some(Ref::Collection(source, rest.into())),
        (Source::Archive, "i") if archive::valid_identifier(rest) => Some(Ref::Collection(source, rest.into())),
        (Source::Audius, "u") | (Source::Jamendo, "r") if valid_plain_id(rest) => Some(Ref::Artist(source, rest.into())),
        (Source::Archive, "t") => {
            let (ident, file) = rest.split_once('/')?;
            if archive::valid_identifier(ident) && !file.is_empty() && !file.split('/').any(|p| p == ".." || p.is_empty()) {
                Some(Ref::Track(source, rest.into()))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn valid_plain_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The discover id of a stored track.
pub fn track_id_for(source: &str, source_id: &str) -> String {
    format!("{source}:t:{source_id}")
}

/// An `https://` URL as it is, anything else `None` (the window loads these
/// into `<img>` and `<audio>`).
pub fn safe_https(url: &str) -> Option<String> {
    let u = url.trim();
    (u.starts_with("https://") && u.len() < 2048 && !u.chars().any(|c| c.is_control() || c == ' ')).then(|| u.to_string())
}

/// Licence pages are often `http://creativecommons.org/...`: links only.
pub fn safe_https_or_http(url: &str) -> Option<String> {
    let u = url.trim();
    if u.starts_with("http://") && u.len() < 2048 && !u.chars().any(|c| c.is_control() || c == ' ') {
        return Some(u.to_string());
    }
    safe_https(u)
}

/* ── Licences ────────────────────────────────────────────────── */

/// A Creative Commons or public-domain URL → a short name
/// (`CC BY-NC-SA 3.0`, `CC0`, `Public domain`); `None` for anything else.
pub fn license_name(url: &str) -> Option<String> {
    let u = url.trim().to_ascii_lowercase();
    let rest = u.split("creativecommons.org/").nth(1)?;
    let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        ["publicdomain", "zero", ver, ..] => Some(format!("CC0 {ver}")),
        ["publicdomain", "zero"] => Some("CC0".into()),
        ["publicdomain", ..] => Some("Public domain".into()),
        ["licenses", kind, ver, ..] => Some(format!("CC {} {ver}", kind.to_ascii_uppercase())),
        ["licenses", kind] => Some(format!("CC {}", kind.to_ascii_uppercase())),
        _ => None,
    }
}

/// Whether a licence URL lets anyone keep a copy: any Creative Commons
/// licence (they all allow non-commercial copying with attribution) or a
/// public-domain mark.
pub fn license_allows_copy(url: &str) -> bool {
    license_name(url).is_some()
}

/// The download rule, per source: Jamendo when the track says
/// `audiodownload_allowed`; the Archive when the item carries a Creative
/// Commons or public-domain licence and is not in a stream-only collection
/// (the parsers set `downloadable` from those); Audius never (most tracks
/// are "All rights reserved": free to stream, not to keep).
pub fn may_download(t: &DTrack) -> bool {
    if !t.downloadable || t.download_url.is_empty() {
        return false;
    }
    match Source::parse(&t.source) {
        Some(Source::Jamendo) => jamendo::download_url_ok(&t.download_url),
        Some(Source::Archive) => license_allows_copy(&t.license_url) && t.download_url.starts_with("https://archive.org/download/"),
        _ => false,
    }
}

/* ── Genres, moods, language ─────────────────────────────────── */

/// The genres the window and the assistant offer, the same ids for every
/// source (each client maps them to what its API knows).
pub const GENRES: &[&str] = &[
    "ambient", "blues", "classical", "electronic", "folk", "hiphop", "jazz", "lofi", "metal", "pop",
    "reggae", "rock", "soundtrack", "world",
];

/// Moods (Audius and Jamendo; the Archive has none).
pub const MOODS: &[&str] = &["relaxed", "happy", "sad", "energetic", "romantic", "dark", "epic"];

/// Archive collections offered by name.
pub const COLLECTIONS: &[&str] = &["live", "78rpm", "netlabels", "audio"];

/// A loose genre name ("Jazz", "hip hop", "lo-fi") → one of [`GENRES`].
pub fn genre_id(raw: &str) -> Option<&'static str> {
    let k: String = raw.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    let id = match k.as_str() {
        "hiphop" | "hiphoprap" | "rap" => "hiphop",
        "lofi" | "chillhop" => "lofi",
        "electro" | "electronica" | "edm" | "techno" | "house" => "electronic",
        "film" | "filmmusic" | "score" | "cinematic" => "soundtrack",
        "worldmusic" | "international" => "world",
        "heavymetal" => "metal",
        "chillout" | "chill" => "ambient",
        "orchestral" | "classic" => "classical",
        other => return GENRES.iter().copied().find(|g| *g == other),
    };
    Some(id)
}

/// A loose mood ("relaxing", "chill", "calm", "rilassante") → one of [`MOODS`].
pub fn mood_id(raw: &str) -> Option<&'static str> {
    let k = raw.trim().to_lowercase();
    let id = match k.as_str() {
        "relaxed" | "relaxing" | "relax" | "calm" | "peaceful" | "chill" | "mellow" | "soft" | "rilassante" => "relaxed",
        "happy" | "cheerful" | "upbeat" | "joyful" | "allegro" => "happy",
        "sad" | "melancholy" | "melancholic" | "triste" => "sad",
        "energetic" | "energy" | "workout" | "party" | "energico" => "energetic",
        "romantic" | "love" | "romantico" => "romantic",
        "dark" | "brooding" | "gloomy" | "cupo" => "dark",
        "epic" | "heroic" | "powerful" | "epico" => "epic",
        _ => return None,
    };
    Some(id)
}

/// The desktop language (`it`, `pt-BR`, ...) → `(ISO 639-1, ISO 639-2/B,
/// English name)`, for the sources' language filters. `None` for anything
/// that is not one of the desktop's languages.
pub fn language(lang: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let base = lang.trim().split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    const TABLE: &[(&str, &str, &str)] = &[
        ("bg", "bul", "Bulgarian"), ("cs", "cze", "Czech"), ("da", "dan", "Danish"), ("de", "ger", "German"),
        ("el", "gre", "Greek"), ("en", "eng", "English"), ("es", "spa", "Spanish"), ("et", "est", "Estonian"),
        ("fi", "fin", "Finnish"), ("fr", "fre", "French"), ("ga", "gle", "Irish"), ("hr", "hrv", "Croatian"),
        ("hu", "hun", "Hungarian"), ("it", "ita", "Italian"), ("lt", "lit", "Lithuanian"), ("lv", "lav", "Latvian"),
        ("mt", "mlt", "Maltese"), ("nl", "dut", "Dutch"), ("pl", "pol", "Polish"), ("pt", "por", "Portuguese"),
        ("ro", "rum", "Romanian"), ("ru", "rus", "Russian"), ("sk", "slo", "Slovak"), ("sl", "slv", "Slovenian"),
        ("sv", "swe", "Swedish"), ("uk", "ukr", "Ukrainian"),
    ];
    TABLE.iter().copied().find(|(code, _, _)| *code == base)
}

/* ── Queries ─────────────────────────────────────────────────── */

/// What to list.
#[derive(Debug, Clone, Default)]
pub struct Query {
    /// `trending` (default), `search`, `genre`, `mood`, `playlists`,
    /// `collection` (Archive), `featured` (Jamendo).
    pub view: String,
    pub query: String,
    pub genre: Option<&'static str>,
    pub mood: Option<&'static str>,
    pub collection: Option<String>,
    /// The desktop language, for suggestions.
    pub lang: String,
    pub limit: usize,
    /// Skip this many results (the window's "load more"; the Archive turns
    /// it into a page of `limit`).
    pub offset: usize,
}

impl Query {
    pub fn limit(&self) -> usize {
        if self.limit == 0 { 24 } else { self.limit.clamp(1, 50) }
    }

    /// The offset, bounded (sources refuse very deep pages).
    pub fn offset(&self) -> usize {
        self.offset.min(2000)
    }

    /// `&offset=n` for sources that take one, empty on the first page.
    pub fn offset_param(&self) -> String {
        if self.offset() == 0 { String::new() } else { format!("&offset={}", self.offset()) }
    }
}

/// The shared HTTP client: the plugin's User-Agent, short timeouts.
pub fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(crate::artwork::USER_AGENT)
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(8))
            .build()
            .unwrap_or_default()
    })
}

/// GET a JSON document.
pub async fn get_json(url: &str) -> Result<Json, AppError> {
    let resp = http().get(url).send().await.map_err(AppError::Http)?;
    let status = resp.status();
    if !status.is_success() {
        return Err(AppError::Internal(format!("the source answered {status}")));
    }
    resp.json::<Json>().await.map_err(|e| AppError::Internal(format!("unreadable answer: {e}")))
}

/// The user's Jamendo client ID, if they entered one.
pub fn jamendo_key(db: &Db, uid: &str) -> Option<String> {
    library::setting(db, uid, jamendo::SETTING).filter(|k| jamendo::valid_key(k))
}

/// The sources this user can use: Audius and the Archive always, Jamendo
/// only with their own key.
pub fn sources(db: &Db, uid: &str) -> Vec<Source> {
    let mut out = vec![Source::Audius, Source::Archive];
    if jamendo_key(db, uid).is_some() {
        out.push(Source::Jamendo);
    }
    out
}

/// A source is usable for this user (Jamendo needs the key).
pub fn usable(db: &Db, uid: &str, source: Source) -> Result<(), AppError> {
    if source == Source::Jamendo && jamendo_key(db, uid).is_none() {
        return Err(AppError::BadRequest(
            "Jamendo needs the user's own client ID, entered in the Music settings".into(),
        ));
    }
    Ok(())
}

/// List tracks and collections from one source.
pub async fn browse(db: &Db, uid: &str, source: Source, q: &Query) -> Result<Page, AppError> {
    usable(db, uid, source)?;
    let page = match source {
        Source::Audius => audius::browse(q).await?,
        Source::Archive => archive::browse(q).await?,
        Source::Jamendo => {
            let key = jamendo_key(db, uid).unwrap_or_default();
            jamendo::browse(&key, q).await?
        }
    };
    remember(&page.tracks);
    Ok(page)
}

/// A collection's tracks.
pub async fn collection(db: &Db, uid: &str, id: &str) -> Result<(DCollection, Vec<DTrack>), AppError> {
    let out = match parse_id(id) {
        Some(Ref::Collection(source, sid)) => {
            usable(db, uid, source)?;
            match source {
                Source::Audius => audius::playlist(&sid).await?,
                Source::Archive => archive::item(&sid).await?,
                Source::Jamendo => {
                    let key = jamendo_key(db, uid).unwrap_or_default();
                    jamendo::album(&key, &sid).await?
                }
            }
        }
        Some(Ref::Artist(source, sid)) => {
            usable(db, uid, source)?;
            match source {
                Source::Audius => audius::artist(&sid).await?,
                Source::Jamendo => {
                    let key = jamendo_key(db, uid).unwrap_or_default();
                    jamendo::artist(&key, &sid).await?
                }
                Source::Archive => return Err(AppError::BadRequest(format!("not a collection id: {id}"))),
            }
        }
        _ => return Err(AppError::BadRequest(format!("not a collection id: {id}"))),
    };
    remember(&out.1);
    Ok(out)
}

/// One track straight from its source (not the cache).
pub async fn fetch_track(db: &Db, uid: &str, source: Source, sid: &str) -> Result<DTrack, AppError> {
    usable(db, uid, source)?;
    let t = match source {
        Source::Audius => audius::track(sid).await?,
        Source::Archive => {
            let (ident, _) = sid.split_once('/').ok_or_else(|| AppError::BadRequest("bad Archive track id".into()))?;
            let (_, tracks) = archive::item(ident).await?;
            tracks
                .into_iter()
                .find(|t| t.source_id == sid)
                .ok_or_else(|| AppError::NotFound("that file is not in the Archive item".into()))?
        }
        Source::Jamendo => {
            let key = jamendo_key(db, uid).unwrap_or_default();
            jamendo::track(&key, sid).await?
        }
    };
    remember(std::slice::from_ref(&t));
    Ok(t)
}

/* ── Recent results ──────────────────────────────────────────── */

const CACHE_MAX: usize = 4000;

/// Tracks listed lately, by discover id, so playing a result does not ask
/// the source again. Public data: shared by every user of the process.
fn cache() -> &'static Mutex<HashMap<String, DTrack>> {
    static C: OnceLock<Mutex<HashMap<String, DTrack>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn remember(tracks: &[DTrack]) {
    if let Ok(mut c) = cache().lock() {
        if c.len() + tracks.len() > CACHE_MAX {
            c.clear();
        }
        for t in tracks {
            c.insert(t.id.clone(), t.clone());
        }
    }
}

fn cached(id: &str) -> Option<DTrack> {
    cache().lock().ok()?.get(id).cloned()
}

/// Discover ids (tracks or collections) → tracks, in order. Tracks listed
/// lately come from the cache; others, and collections, from the source.
pub async fn resolve(db: &Db, uid: &str, ids: &[String]) -> Result<Vec<DTrack>, AppError> {
    let mut out: Vec<DTrack> = Vec::new();
    for id in ids.iter().take(500) {
        match parse_id(id) {
            Some(Ref::Track(source, sid)) => {
                usable(db, uid, source)?;
                match cached(&track_id_for(source.key(), &sid)) {
                    Some(t) => out.push(t),
                    None => out.push(fetch_track(db, uid, source, &sid).await?),
                }
            }
            Some(Ref::Collection(..) | Ref::Artist(..)) => out.extend(collection(db, uid, id).await?.1),
            None => return Err(AppError::BadRequest(format!("not a discover id: {id}"))),
        }
    }
    Ok(out)
}

/* ── Stored rows ─────────────────────────────────────────────── */

/// The pseudo path a stored stream row has (unique per user).
pub fn row_path(t: &DTrack) -> String {
    format!("discover:{}", t.id)
}

/// Turn tracks into `music_tracks` rows (insert, or refresh what the source
/// says now) and return them as library tracks, in order.
pub fn store_tracks(db: &Db, uid: &str, list: &[DTrack]) -> Result<Vec<Track>, AppError> {
    let mut ids: Vec<String> = Vec::with_capacity(list.len());
    for t in list.iter().take(2000) {
        let path = row_path(t);
        let stream = safe_https(&t.stream_url).unwrap_or_default();
        if stream.is_empty() {
            continue;
        }
        db.execute(
            "INSERT INTO music_tracks (id, user_id, path, folder, ext, title, artist, album, album_artist, genre, \
               track_no, duration_ms, external, looked_up, source, source_id, remote_url, artwork_url, license, \
               license_url, page_url, downloadable) \
             VALUES (?1, ?2, ?3, '', ?4, ?5, ?6, ?7, ?6, ?8, ?9, ?10, 1, 1, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18) \
             ON CONFLICT(user_id, path) DO UPDATE SET title = excluded.title, artist = excluded.artist, \
               album = excluded.album, album_artist = excluded.album_artist, genre = excluded.genre, \
               track_no = excluded.track_no, duration_ms = excluded.duration_ms, remote_url = excluded.remote_url, \
               artwork_url = excluded.artwork_url, license = excluded.license, license_url = excluded.license_url, \
               page_url = excluded.page_url, downloadable = excluded.downloadable",
            &[
                Value::text(uuid::Uuid::new_v4().to_string()),
                Value::text(uid),
                Value::text(&path),
                Value::text(&t.ext),
                Value::text(clip(&t.title, 300)),
                Value::text(clip(&t.artist, 300)),
                Value::text(clip(&t.album, 300)),
                Value::text(clip(&t.genre, 80)),
                Value::Int(t.track_no.clamp(0, 9999)),
                Value::Int(t.duration_s.clamp(0, 48 * 3600) * 1000),
                Value::text(&t.source),
                Value::text(&t.source_id),
                Value::text(&stream),
                Value::text(safe_https(&t.artwork).unwrap_or_default()),
                Value::text(clip(&t.license, 120)),
                Value::text(safe_https_or_http(&t.license_url).unwrap_or_default()),
                Value::text(safe_https(&t.page_url).unwrap_or_default()),
                Value::Int(i64::from(may_download(t))),
            ],
        )?;
        let rows = db.query(
            "SELECT id FROM music_tracks WHERE user_id = ?1 AND path = ?2",
            &[Value::text(uid), Value::text(&path)],
        )?;
        if let Some(r) = rows.first() {
            ids.push(as_text(&r[0]));
        }
    }
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    library::tracks(db, uid, &TrackFilter { ids: Some(ids.join(",")), limit: Some(5000), ..Default::default() })
}

fn clip(s: &str, n: usize) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(n).collect()
}

/// The stored row for a discover track id, if the user has one.
pub fn stored_row(db: &Db, uid: &str, discover_id: &str) -> Result<Option<Track>, AppError> {
    let rows = db.query(
        "SELECT id FROM music_tracks WHERE user_id = ?1 AND path = ?2",
        &[Value::text(uid), Value::text(format!("discover:{discover_id}"))],
    )?;
    match rows.first() {
        Some(r) => library::track(db, uid, &as_text(&r[0])),
        None => Ok(None),
    }
}

/// The discover ids of the streamed tracks this user starred.
pub fn favorite_ids(db: &Db, uid: &str) -> Result<std::collections::HashSet<String>, AppError> {
    Ok(db
        .query(
            "SELECT t.path FROM music_tracks t JOIN music_favorites f ON f.user_id = t.user_id AND f.track_id = t.id \
             WHERE t.user_id = ?1 AND t.source != ''",
            &[Value::text(uid)],
        )?
        .iter()
        .filter_map(|r| as_text(&r[0]).strip_prefix("discover:").map(str::to_string))
        .collect())
}

/// Results as JSON, each track with `favorite` (stars the user gave it).
pub fn tracks_json(db: &Db, uid: &str, tracks: &[DTrack]) -> Json {
    let favs = favorite_ids(db, uid).unwrap_or_default();
    Json::Array(
        tracks
            .iter()
            .map(|t| {
                let mut v = serde_json::to_value(t).unwrap_or(Json::Null);
                v["favorite"] = json!(favs.contains(&t.id));
                v
            })
            .collect(),
    )
}

/* ── Downloads ───────────────────────────────────────────────── */

/// The largest file a download writes.
const MAX_DOWNLOAD: u64 = 400 * 1024 * 1024;

/// A file or folder name from a tag: no separators, no control or reserved
/// characters, no leading dots, bounded; `fallback` when nothing is left.
pub fn sanitize_component(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']);
    let bounded: String = trimmed.chars().take(100).collect();
    let bounded = bounded.trim().to_string();
    if bounded.is_empty() || bounded == "." || bounded == ".." {
        fallback.to_string()
    } else {
        bounded
    }
}

/// Where the user's downloads go: the first default music folder
/// (`~/Music`, or the XDG music directory).
pub fn music_dir(home: &Path) -> PathBuf {
    paths::default_folders(home).into_iter().next().unwrap_or_else(|| home.join("Music"))
}

/// `<music>/<Artist>/<Album or "Discover">/<Title>.<ext>`, with " (2)", " (3)"
/// added while the name is taken.
pub fn download_path(home: &Path, t: &DTrack) -> PathBuf {
    let dir = music_dir(home)
        .join(sanitize_component(&t.artist, "Unknown artist"))
        .join(sanitize_component(&t.album, "Discover"));
    let ext = if ["mp3", "ogg", "flac", "m4a", "opus"].contains(&t.ext.as_str()) { t.ext.as_str() } else { "mp3" };
    let stem = sanitize_component(&t.title, "Track");
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while path.exists() && n < 1000 {
        path = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    path
}

/// What a finished download gives back.
pub struct Downloaded {
    pub track: Track,
    pub path: PathBuf,
    pub tagged: bool,
}

/// Download a track the source lets the user keep, tag it and index it.
/// `id` is a discover track id or the id of a stored stream row. The
/// source is asked again, so a licence that changed is honoured.
pub async fn download(db: &Db, uid: &str, home: &Path, id: &str) -> Result<Downloaded, AppError> {
    let discover_id = if parse_id(id).is_some() {
        id.to_string()
    } else {
        let row = library::track(db, uid, id)?.ok_or_else(|| AppError::NotFound("track not found".into()))?;
        if !row.is_stream() {
            return Err(AppError::BadRequest("that track is already a file in the library".into()));
        }
        track_id_for(&row.source, &row.source_id)
    };
    let Some(Ref::Track(source, sid)) = parse_id(&discover_id) else {
        return Err(AppError::BadRequest("only a single track can be downloaded".into()));
    };
    let t = fetch_track(db, uid, source, &sid).await?;
    if !may_download(&t) {
        return Err(AppError::BadRequest(match source {
            Source::Audius => "Audius tracks are for streaming only".to_string(),
            _ => "the licence of this track does not allow downloads".to_string(),
        }));
    }
    let target = download_path(home, &t);
    if !paths::folder_allowed(home, &target) {
        return Err(AppError::BadRequest("the music folder is outside the home".into()));
    }
    if let Some(dir) = target.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let part = target.with_extension("part");
    let result = fetch_to(&t.download_url, &part).await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(e);
    }
    tokio::fs::rename(&part, &target).await?;
    let edits = tags::TagEdits {
        title: Some(t.title.clone()).filter(|s| !s.is_empty()),
        artist: Some(t.artist.clone()).filter(|s| !s.is_empty()),
        album: Some(if t.album.is_empty() { "Discover".into() } else { t.album.clone() }),
        genre: Some(t.genre.clone()).filter(|s| !s.is_empty()),
        track_no: Some(t.track_no).filter(|n| *n > 0),
        license: Some(t.license.clone()).filter(|s| !s.is_empty()),
        license_url: Some(t.license_url.clone()).filter(|s| !s.is_empty()),
        ..Default::default()
    };
    let tag_path = target.clone();
    let tagged = tokio::task::spawn_blocking(move || tags::write_tags(&tag_path, &edits))
        .await
        .map(|r| r.is_ok())
        .unwrap_or(false);
    let opened = library::open_paths(db, uid, home, &[target.to_string_lossy().into_owned()]).await?;
    let track = opened.tracks.into_iter().next().ok_or_else(|| AppError::Internal("the download could not be indexed".into()))?;
    Ok(Downloaded { track, path: target, tagged })
}

/// Stream `url` into `path`, refusing pages that are not audio and files
/// over [`MAX_DOWNLOAD`].
async fn fetch_to(url: &str, path: &Path) -> Result<(), AppError> {
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;
    let client = reqwest::Client::builder()
        .user_agent(crate::artwork::USER_AGENT)
        .timeout(Duration::from_secs(600))
        .connect_timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_default();
    let resp = client.get(url).send().await.map_err(AppError::Http)?;
    if !resp.status().is_success() {
        return Err(AppError::Internal(format!("the source answered {}", resp.status())));
    }
    let ctype = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !(ctype.starts_with("audio/") || ctype.starts_with("application/octet-stream") || ctype.starts_with("application/ogg")) {
        return Err(AppError::Internal("the source did not send an audio file".into()));
    }
    if resp.content_length().is_some_and(|n| n > MAX_DOWNLOAD) {
        return Err(AppError::BadRequest("the file is too large".into()));
    }
    let mut file = tokio::fs::File::create(path).await?;
    let mut written: u64 = 0;
    let mut body = resp.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(AppError::Http)?;
        written += chunk.len() as u64;
        if written > MAX_DOWNLOAD {
            return Err(AppError::BadRequest("the file is too large".into()));
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(())
}

/* ── For the model ───────────────────────────────────────────── */

/// The compact form of a result the model reads.
pub fn brief_track(t: &DTrack) -> Json {
    json!({
        "id": t.id,
        "title": t.title,
        "artist": t.artist,
        "album": t.album,
        "duration_s": t.duration_s,
        "license": if t.license.is_empty() { Json::Null } else { json!(t.license) },
        "downloadable": t.downloadable,
    })
}

pub fn brief_collection(c: &DCollection) -> Json {
    json!({
        "id": c.id,
        "title": c.title,
        "artist": c.artist,
        "year": c.year,
        "tracks": if c.tracks > 0 { json!(c.tracks) } else { Json::Null },
        "license": if c.license.is_empty() { Json::Null } else { json!(c.license) },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_parse_per_source_and_kind() {
        assert_eq!(parse_id("audius:t:Q4WOa29"), Some(Ref::Track(Source::Audius, "Q4WOa29".into())));
        assert_eq!(parse_id("audius:p:DOPRl"), Some(Ref::Collection(Source::Audius, "DOPRl".into())));
        assert_eq!(parse_id("jamendo:t:1532771"), Some(Ref::Track(Source::Jamendo, "1532771".into())));
        assert_eq!(parse_id("jamendo:a:145774"), Some(Ref::Collection(Source::Jamendo, "145774".into())));
        assert_eq!(parse_id("audius:u:nlGNe"), Some(Ref::Artist(Source::Audius, "nlGNe".into())));
        assert_eq!(parse_id("jamendo:r:7872"), Some(Ref::Artist(Source::Jamendo, "7872".into())));
        assert_eq!(parse_id("archive:u:x"), None);
        assert_eq!(
            parse_id("archive:i:gd77-05-08.sbd.hicks.4982.sbeok.shnf"),
            Some(Ref::Collection(Source::Archive, "gd77-05-08.sbd.hicks.4982.sbeok.shnf".into()))
        );
        assert_eq!(
            parse_id("archive:t:gd77-05-08.sbd/gd77-05-08eaton-d1t01.mp3"),
            Some(Ref::Track(Source::Archive, "gd77-05-08.sbd/gd77-05-08eaton-d1t01.mp3".into()))
        );
        for bad in [
            "", "audius", "audius:t:", "audius:x:1", "spotify:t:1", "audius:t:a/b", "archive:t:ident/../etc",
            "archive:i:bad id", "archive:t:noslash", "jamendo:t:1;drop",
        ] {
            assert_eq!(parse_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn licences_are_named_and_decide_downloads() {
        assert_eq!(license_name("http://creativecommons.org/licenses/by-nc-sa/3.0/").as_deref(), Some("CC BY-NC-SA 3.0"));
        assert_eq!(license_name("https://creativecommons.org/publicdomain/zero/1.0/").as_deref(), Some("CC0 1.0"));
        assert_eq!(license_name("http://creativecommons.org/publicdomain/mark/1.0/").as_deref(), Some("Public domain"));
        assert_eq!(license_name("https://example.com/licence"), None);
        assert_eq!(license_name(""), None);

        let jam = DTrack {
            source: "jamendo".into(),
            downloadable: true,
            download_url: "https://prod-1.storage.jamendo.com/download/track/1/mp32/".into(),
            ..Default::default()
        };
        assert!(may_download(&jam));
        assert!(!may_download(&DTrack { downloadable: false, ..jam.clone() }));
        assert!(!may_download(&DTrack { download_url: "https://evil.example/x.mp3".into(), ..jam.clone() }));

        let ia = DTrack {
            source: "archive".into(),
            downloadable: true,
            license_url: "http://creativecommons.org/licenses/by/3.0/".into(),
            download_url: "https://archive.org/download/item/file.mp3".into(),
            ..Default::default()
        };
        assert!(may_download(&ia));
        assert!(!may_download(&DTrack { license_url: String::new(), ..ia.clone() }));
        assert!(!may_download(&DTrack { download_url: "https://elsewhere.org/download/x".into(), ..ia.clone() }));

        let au = DTrack { source: "audius".into(), downloadable: true, download_url: "https://x/y".into(), ..Default::default() };
        assert!(!may_download(&au), "Audius is streaming only");
    }

    #[test]
    fn names_from_tags_cannot_escape_the_music_folder() {
        assert_eq!(sanitize_component("AC/DC", "x"), "AC_DC");
        assert_eq!(sanitize_component("..", "Fallback"), "Fallback");
        assert_eq!(sanitize_component("../../etc/passwd", "x"), "_.._etc_passwd");
        assert_eq!(sanitize_component("  .hidden  ", "x"), "hidden");
        assert_eq!(sanitize_component("a\u{0}b\nc", "x"), "a b c");
        assert_eq!(sanitize_component("What? <Live>: \"1977\"", "x"), "What_ _Live__ _1977_");
        assert_eq!(sanitize_component("", "Discover"), "Discover");
        assert_eq!(sanitize_component(&"x".repeat(300), "y").chars().count(), 100);

        let home = tempfile::tempdir().unwrap();
        let t = DTrack { artist: "../Evil".into(), album: String::new(), title: "Song/One".into(), ext: "exe".into(), ..Default::default() };
        let p = download_path(home.path(), &t);
        assert!(p.starts_with(home.path().join("Music")), "{}", p.display());
        assert!(p.ends_with("_Evil/Discover/Song_One.mp3"), "{}", p.display());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"x").unwrap();
        assert!(download_path(home.path(), &t).ends_with("Song_One (2).mp3"));
    }

    #[test]
    fn loose_genres_moods_and_languages() {
        assert_eq!(genre_id("Hip-Hop/Rap"), Some("hiphop"));
        assert_eq!(genre_id("Lo-Fi"), Some("lofi"));
        assert_eq!(genre_id("JAZZ"), Some("jazz"));
        assert_eq!(genre_id("polka"), None);
        assert_eq!(mood_id("rilassante"), Some("relaxed"));
        assert_eq!(mood_id("Chill"), Some("relaxed"));
        assert_eq!(mood_id("bizarre"), None);
        assert_eq!(language("it-IT"), Some(("it", "ita", "Italian")));
        assert_eq!(language("pt_BR").map(|l| l.0), Some("pt"));
        assert_eq!(language("xx"), None);
    }

    #[test]
    fn stored_rows_are_kept_out_of_the_library_and_the_scan() {
        let dir = tempfile::tempdir().unwrap();
        let db = library::test_db::open(dir.path());
        let t = DTrack {
            id: "audius:t:abc".into(),
            source: "audius".into(),
            source_id: "abc".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            duration_s: 200,
            artwork: "https://img.example/a.jpg".into(),
            license: "All rights reserved".into(),
            page_url: "https://audius.co/a/song".into(),
            stream_url: "https://api.audius.co/v1/tracks/abc/stream?app_name=Lite".into(),
            ext: "mp3".into(),
            ..Default::default()
        };
        let first = store_tracks(&db, "u", std::slice::from_ref(&t)).unwrap();
        assert_eq!(first.len(), 1);
        let again = store_tracks(&db, "u", &[DTrack { title: "Song (new title)".into(), ..t.clone() }]).unwrap();
        assert_eq!(again[0].id, first[0].id, "one row per source track");
        assert_eq!(again[0].title, "Song (new title)");
        let json = again[0].json(dir.path());
        assert_eq!(json["source"], "audius");
        assert_eq!(json["discover_id"], "audius:t:abc");
        assert_eq!(json["stream_url"], "https://api.audius.co/v1/tracks/abc/stream?app_name=Lite");
        assert_eq!(json["cover_url"], "https://img.example/a.jpg");
        assert_eq!(json["downloadable"], false);
        // Out of the library views, in favourites and by id.
        assert!(library::tracks(&db, "u", &TrackFilter::default()).unwrap().is_empty());
        crate::store::set_favorite(&db, "u", &[first[0].id.clone()], true).unwrap();
        let favs = library::tracks(&db, "u", &TrackFilter { favorites: Some(true), ..Default::default() }).unwrap();
        assert_eq!(favs.len(), 1);
        let pl = crate::store::create_playlist(&db, "u", "Mix", &[first[0].id.clone()]).unwrap();
        assert_eq!(crate::store::playlist_tracks(&db, "u", &pl).unwrap().len(), 1);
        // A scan of an empty library keeps it.
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join("Music")).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(library::scan(&db, "u", &home, false)).unwrap();
        assert!(library::track(&db, "u", &first[0].id).unwrap().is_some(), "the scan leaves stream rows alone");
        assert!(stored_row(&db, "u", "audius:t:abc").unwrap().is_some());
        let marked = tracks_json(&db, "u", std::slice::from_ref(&t));
        assert_eq!(marked[0]["favorite"], true);
        assert!(marked[0].get("download_url").is_none(), "download URLs stay on the server");
        // A non-https stream is never stored.
        let bad = DTrack { id: "audius:t:x".into(), stream_url: "http://plain/x".into(), ..t };
        assert!(store_tracks(&db, "u", &[bad]).unwrap().is_empty());
    }
}
