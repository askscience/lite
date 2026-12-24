//! What a page shows, as a column of blocks (chips, a hero, shelves, a grid
//! of cards, a list of songs, folders, a status), built from the store on
//! the UI thread (SQLite answers in milliseconds) or from the network
//! worker's answers (Radio Browser, Discover). Painting and layout read the
//! blocks; nothing here draws.

use lite_music_core::discover::{self, DCollection, DTrack, Page, Query, Source};
use lite_music_core::library::{self, AlbumFilter, Track, TrackFilter};
use lite_music_core::store::{self, StationInfo};
use lite_ui::i18n;
use lite_ui::icons::{self, IconFn};
use lite_ui::pinned::{TagGroup, Tag};
use lite_ui::media::{HeroItem, Shape};
use serde_json::Value;

use crate::net::{Done, Job, RadioQ};
use crate::{t, Act, Detail, LibView, Music, RadioList, Section, DISCOVER_PAGE, RADIO_PAGE, USER};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CardKind {
    Album,
    Artist,
    Genre,
    Playlist,
    Station,
    DTrack,
    DColl,
}

#[derive(Clone, Debug)]
pub struct Card {
    pub kind: CardKind,
    pub title: String,
    pub sub: String,
    /// A cover URL (library `/api/music/cover/…`, `https://…`).
    pub art: String,
    /// The album, artist, genre, playlist id, station uuid, discover id.
    pub key: String,
    /// The album's artist.
    pub key2: String,
    pub station: Option<Box<StationInfo>>,
}

impl Card {
    pub fn icon(&self) -> &'static str {
        match self.kind {
            CardKind::Artist => "ui/user",
            CardKind::Station => "ui/broadcast",
            CardKind::Playlist => "ui/list-ordered",
            CardKind::Genre => "ui/list",
            _ => "ui/music",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Song {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub dur_ms: i64,
    pub fav: bool,
    /// A Discover track (its id is a discover id, stored when played).
    pub discover: bool,
    pub page_url: String,
    pub downloadable: bool,
}

impl Song {
    fn of(t: &Track) -> Song {
        Song {
            id: t.id.clone(),
            title: if t.title.is_empty() { file_name(&t.path) } else { t.title.clone() },
            artist: t.artist.clone(),
            album: t.album.clone(),
            album_artist: if t.album_artist.is_empty() { t.artist.clone() } else { t.album_artist.clone() },
            dur_ms: t.duration_ms,
            fav: t.favorite,
            discover: false,
            page_url: t.page_url.clone(),
            downloadable: false,
        }
    }

    fn of_discover(t: &DTrack) -> Song {
        Song {
            id: t.id.clone(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            album_artist: t.artist.clone(),
            dur_ms: t.duration_s * 1000,
            fav: false,
            discover: true,
            page_url: t.page_url.clone(),
            downloadable: discover::may_download(t),
        }
    }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChipAct {
    RadioList(RadioList),
    Country,
    DSource(&'static str),
    DView(&'static str),
    /// Opens the menu of Discover's sources.
    Source,
    /// The views of a narrow row ([`fold`]): opens the menu of these chips.
    Views(Vec<Chip>),
}

#[derive(Clone, Debug)]
pub struct Chip {
    pub label: String,
    pub on: bool,
    pub act: ChipAct,
    pub icon: Option<IconFn>,
    /// The chip opens a menu (a chevron after its label).
    pub menu: bool,
}

/// The icon follows from what the chip does.
impl PartialEq for Chip {
    fn eq(&self, o: &Chip) -> bool {
        (&self.label, self.on, &self.act, self.menu) == (&o.label, o.on, &o.act, o.menu)
    }
}

impl Chip {
    pub fn new(label: impl Into<String>, on: bool, act: ChipAct) -> Chip {
        Chip { label: label.into(), on, act, icon: None, menu: false }
    }
}

#[derive(Clone, Debug)]
pub enum Block {
    Chips(Vec<Chip>),
    /// The home's head, one of its items at a time, each with its picture; `play` the discover ids
    /// (or library ids when `local`) its Listen buttons play.
    Hero { items: Vec<(String, HeroItem)>, songs: Vec<Song> },
    Shelf { title: String, cards: Vec<Card>, first: usize, shape: Shape },
    Title(String),
    /// The head of a page: a small line, a title, a line under it, its picture if it has
    /// one and what it can do.
    Page { art: String, eyebrow: String, title: String, meta: String, acts: Vec<Act> },
    Grid { cards: Vec<Card>, shape: Shape },
    /// `one`: all by one artist and of one album, which the page says already.
    Songs { list: Vec<Song>, playlist: Option<String>, one: bool },
    /// Sub-folders: path, name, tracks.
    Folders(Vec<(String, String, i64)>),
    Status { icon: &'static str, title: String, body: String, busy: bool },
    More,
}

/// Radio's genre chips (Radio Browser tags; a few names differ there).
pub const RADIO_TAGS: [&str; 16] = ["pop", "rock", "jazz", "classical", "news", "talk", "dance", "electronic", "ambient", "oldies", "hiphop", "metal", "reggae", "folk", "blues", "world"];
pub const RADIO_COUNTRIES: [&str; 39] = [
    "AR", "AT", "AU", "BE", "BG", "BR", "CA", "CH", "CZ", "DE", "DK", "EE", "ES", "FI", "FR", "GB", "GR", "HR", "HU", "IE", "IN", "IT", "JP", "LT", "LV", "MT", "MX", "NL", "NO", "PL", "PT", "RO", "RU", "SE", "SI", "SK", "TR", "UA", "US",
];
pub const GENRES: [&str; 14] = ["ambient", "blues", "classical", "electronic", "folk", "hiphop", "jazz", "lofi", "metal", "pop", "reggae", "rock", "soundtrack", "world"];
pub const MOODS: [&str; 7] = ["relaxed", "happy", "sad", "energetic", "romantic", "dark", "epic"];

fn tag_query(tag: &str) -> &str {
    match tag {
        "hiphop" => "hip hop",
        "world" => "world music",
        _ => tag,
    }
}

fn or_name(s: &'static str, name: &str) -> String {
    if s.is_empty() { name.to_string() } else { s.to_string() }
}

pub fn tag_label(tag: &str) -> String {
    let prefix = if matches!(tag, "news" | "talk" | "dance" | "oldies") { "plugin.music.radio.tag" } else { "plugin.music.discover.genre" };
    or_name(i18n::tn(prefix, tag), tag)
}

fn genre_label(g: &str) -> String {
    or_name(i18n::tn("plugin.music.discover.genre", g), g)
}

fn mood_label(m: &str) -> String {
    or_name(i18n::tn("plugin.music.discover.mood", m), m)
}

/// The desktop language's country (`it_IT.UTF-8` → `IT`), for Radio.
pub fn locale_country() -> String {
    let lang = std::env::var("LC_ALL").ok().filter(|s| !s.is_empty()).or_else(|| std::env::var("LANG").ok()).unwrap_or_default();
    let base = lang.split(['.', '@']).next().unwrap_or("");
    if let Some((l, c)) = base.split_once('_') {
        let c = c.to_ascii_uppercase();
        if RADIO_COUNTRIES.contains(&c.as_str()) {
            return c;
        }
        return match l {
            "en" => "GB",
            "cs" => "CZ",
            "da" => "DK",
            "el" => "GR",
            "et" => "EE",
            "ga" => "IE",
            "sl" => "SI",
            "sv" => "SE",
            "uk" => "UA",
            _ => "",
        }
        .to_string();
    }
    String::new()
}

/// The country Radio lists (`*` worldwide → empty).
pub fn radio_country(m: &Music) -> String {
    match m.saved.radio.country.as_str() {
        "*" => String::new(),
        "" => locale_country(),
        c => c.to_string(),
    }
}

pub fn lang() -> String {
    i18n::language().to_string()
}

pub fn plural(key: &str, n: i64) -> String {
    i18n::tp(key, n, &[("n", &n.to_string())])
}

pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub fn long_duration(ms: i64) -> String {
    let min = (ms / 60_000).max(0);
    if min >= 60 {
        i18n::tf("plugin.music.meta.hours", &[("h", &(min / 60).to_string()), ("n", &(min % 60).to_string())])
    } else {
        i18n::tf("plugin.music.meta.minutes", &[("n", &min.to_string())])
    }
}

fn unknown_artist() -> String {
    t("plugin.music.unknown.artist").to_string()
}

fn unknown_album() -> String {
    t("plugin.music.unknown.album").to_string()
}

fn album_card(v: &Value) -> Card {
    let name = v["name"].as_str().unwrap_or("").to_string();
    let artist = v["artist"].as_str().unwrap_or("").to_string();
    Card {
        kind: CardKind::Album,
        title: if name.is_empty() { unknown_album() } else { name.clone() },
        sub: if artist.is_empty() { unknown_artist() } else { artist.clone() },
        art: v["cover_url"].as_str().unwrap_or("").to_string(),
        key: name,
        key2: artist,
        station: None,
    }
}

fn station_card(s: &StationInfo) -> Card {
    let sub = [s.country.as_str(), s.tags.split(',').next().unwrap_or("")].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · ");
    Card {
        kind: CardKind::Station,
        title: if s.name.is_empty() { t("plugin.music.fallback.station").to_string() } else { s.name.clone() },
        sub,
        art: s.favicon.clone(),
        key: s.stationuuid.clone(),
        key2: String::new(),
        station: Some(Box::new(s.clone())),
    }
}

fn station_of(v: &Value) -> StationInfo {
    StationInfo {
        stationuuid: v["stationuuid"].as_str().unwrap_or("").into(),
        name: v["name"].as_str().unwrap_or("").into(),
        stream_url: v["url_resolved"].as_str().unwrap_or("").into(),
        favicon: v["favicon"].as_str().unwrap_or("").into(),
        tags: v["tags"].as_str().unwrap_or("").into(),
        country: v["country"].as_str().unwrap_or("").into(),
        codec: v["codec"].as_str().unwrap_or("").into(),
        bitrate: v["bitrate"].as_i64().unwrap_or(0),
    }
}

fn dtrack_card(d: &DTrack) -> Card {
    Card {
        kind: CardKind::DTrack,
        title: d.title.clone(),
        sub: if d.artist.is_empty() { unknown_artist() } else { d.artist.clone() },
        art: d.artwork.clone(),
        key: d.id.clone(),
        key2: String::new(),
        station: None,
    }
}

fn dcoll_card(c: &DCollection) -> Card {
    let sub = [c.artist.as_str(), c.year.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · ");
    Card { kind: CardKind::DColl, title: c.title.clone(), sub, art: c.artwork.clone(), key: c.id.clone(), key2: String::new(), station: None }
}

fn status(icon: &'static str, title: impl Into<String>, body: impl Into<String>) -> Block {
    Block::Status { icon, title: title.into(), body: body.into(), busy: false }
}

fn busy() -> Block {
    Block::Status { icon: "ui/music", title: String::new(), body: String::new(), busy: true }
}

fn songs(list: Vec<Track>) -> Vec<Song> {
    list.iter().map(Song::of).collect()
}

fn ask(m: &mut Music, job: Job) {
    if let Some(n) = &mut m.net {
        let t = n.send(job);
        m.waiting.push(t);
    }
}

fn discover_query(m: &Music, offset: usize, limit: usize) -> (Source, Query) {
    let d = &m.saved.discover;
    let source = Source::parse(&d.source).unwrap_or(Source::Audius);
    let (genres, moods) = discover_filters(&d.source, &d.view);
    let mut q = Query { lang: lang(), limit, offset, query: m.query.clone(), ..Default::default() };
    if source == Source::Archive {
        q.collection = Some(d.view.clone());
    } else if d.view == "playlists" || d.view == "featured" {
        q.view = d.view.clone();
    }
    if genres {
        q.genre = d.genre.as_deref().and_then(discover::genre_id);
    }
    if moods {
        q.mood = d.mood.as_deref().and_then(discover::mood_id);
    }
    (source, q)
}

/// Which filter chips a source's view takes (genres, moods).
fn discover_filters(source: &str, view: &str) -> (bool, bool) {
    match (source, view) {
        ("archive", _) => (true, false),
        ("audius", "playlists") => (false, false),
        _ => (true, true),
    }
}

fn discover_views(source: &str) -> &'static [(&'static str, &'static str)] {
    match source {
        "archive" => &[("live", "plugin.music.discover.live"), ("78rpm", "plugin.music.discover.records"), ("netlabels", "plugin.music.discover.netlabels"), ("audio", "plugin.music.discover.community")],
        "jamendo" => &[("trending", "plugin.music.discover.popular"), ("featured", "plugin.music.discover.featured")],
        _ => &[("trending", "plugin.music.discover.trending"), ("playlists", "plugin.music.view.playlists")],
    }
}

/// Builds the page shown (and asks the network for what it needs).
pub fn load(m: &mut Music) {
    m.waiting.clear();
    m.blocks.clear();
    if let Some(d) = m.trail.last().cloned() {
        detail(m, &d);
        return;
    }
    match m.saved.section {
        Section::Home if m.query.is_empty() => home(m),
        Section::Home | Section::Library if !m.query.is_empty() => search(m),
        Section::Home | Section::Library => library_view(m),
        Section::Radio => radio(m, 0),
        Section::Discover => discover_page(m, 0),
    }
}

/// The next page of Radio or Discover.
pub fn load_more(m: &mut Music) {
    m.blocks.retain(|b| !matches!(b, Block::More));
    m.blocks.push(busy());
    match m.saved.section {
        Section::Radio => {
            m.radio_offset += RADIO_PAGE;
            let q = radio_query(m, m.radio_offset);
            ask(m, Job::Radio(q));
        }
        Section::Discover => {
            m.disc_offset += DISCOVER_PAGE;
            let (s, q) = discover_query(m, m.disc_offset, DISCOVER_PAGE);
            ask(m, Job::Discover(s, q));
        }
        _ => {}
    }
}

// ---------- home ----------

/// The home: a banner (the top trending tracks, or the music played
/// last while the sources are out of reach), then shelves: albums played
/// lately (or added lately), the country's popular stations, the trending
/// tracks and the library's newest albums. The network parts come when they
/// come; an empty shelf is left out.
fn home(m: &mut Music) {
    m.dtracks.clear();
    m.stations.clear();
    build_home(m);
    let country = radio_country(m);
    ask(m, Job::Radio(RadioQ { countrycode: country, limit: 16, ..Default::default() }));
    ask(m, Job::Discover(Source::Audius, Query { lang: lang(), limit: 24, ..Default::default() }));
}

/// The track the player has on, from the library or Discover (a station is not one).
fn playing(m: &Music) -> Option<library::Track> {
    if m.ps.kind != "track" || m.ps.track_id.is_empty() || !m.ps.active() {
        return None;
    }
    library::tracks(&m.db, USER, &library::TrackFilter { ids: Some(m.ps.track_id.clone()), ..Default::default() }).ok()?.into_iter().next()
}

/// Puts Home's banner and shelves together again from what is already here.
pub fn rehome(m: &mut Music) {
    build_home(m);
    m.hero = 0;
}

fn build_home(m: &mut Music) {
    let recent = library::recent(&m.db, USER, 60).unwrap_or_default();
    let added = library::albums(&m.db, USER, &AlbumFilter { sort: Some("added".into()), limit: Some(40), ..Default::default() }).unwrap_or(Value::Null);
    let added: Vec<Card> = added.as_array().map(|a| a.iter().map(album_card).collect()).unwrap_or_default();
    let mut blocks = Vec::new();
    // The banner: what is playing, so the window wears its picture; else suggestions.
    if let Some(tr) = playing(m) {
        let s = Song::of(&tr);
        let art = if m.ps.cover.is_empty() { library::cover_url(&tr.cover).unwrap_or_default() } else { m.ps.cover.clone() };
        let item = HeroItem { kicker: t("plugin.music.notify.nowPlaying").into(), kicker_icon: "ui/music", title: s.title.clone(), meta: if tr.genre.is_empty() { s.artist.clone() } else { format!("{} · {}", s.artist, tr.genre) } };
        let songs = std::iter::once(s).chain(recent.iter().filter(|r| r.id != tr.id).map(Song::of)).collect();
        blocks.push(Block::Hero { items: vec![(art, item)], songs });
    } else if !m.dtracks.is_empty() {
        let items = m
            .dtracks
            .iter()
            .take(5)
            .enumerate()
            .map(|(i, d)| {
                let src = Source::parse(&d.source).map(|s| s.name()).unwrap_or("Audius");
                let meta = [d.artist.as_str(), d.genre.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · ");
                (d.artwork.clone(), HeroItem { kicker: i18n::tf("plugin.music.home.trendingNo", &[("n", &(i + 1).to_string()), ("source", src)]), kicker_icon: "ui/music", title: d.title.clone(), meta })
            })
            .collect();
        blocks.push(Block::Hero { items, songs: m.dtracks.iter().map(Song::of_discover).collect() });
    } else if let Some(tr) = recent.first() {
        let s = Song::of(tr);
        let item = HeroItem { kicker: t("plugin.music.home.lastPlayed").into(), kicker_icon: "ui/history", title: s.title.clone(), meta: if tr.genre.is_empty() { s.artist.clone() } else { format!("{} · {}", s.artist, tr.genre) } };
        blocks.push(Block::Hero { items: vec![(library::cover_url(&tr.cover).unwrap_or_default(), item)], songs: recent.iter().map(Song::of).collect() });
    } else if let Some(c) = added.first() {
        // Nothing played yet: the album that came last.
        let songs = library::album_tracks(&m.db, USER, &c.key, Some(c.key2.as_str()).filter(|a| !a.is_empty())).unwrap_or_default();
        let item = HeroItem { kicker: t("plugin.music.home.added").into(), kicker_icon: "ui/history", title: c.title.clone(), meta: c.sub.clone() };
        blocks.push(Block::Hero { items: vec![(c.art.clone(), item)], songs: songs.iter().map(Song::of).collect() });
    }
    m.hero = m.hero.min(5);
    // Albums played lately, one card each.
    let mut seen = std::collections::HashSet::new();
    let mut recent_albums = Vec::new();
    for tr in &recent {
        if !tr.source.is_empty() || tr.album.is_empty() {
            continue;
        }
        let artist = if tr.album_artist.is_empty() { tr.artist.clone() } else { tr.album_artist.clone() };
        if seen.insert(format!("{}\u{1}{artist}", tr.album)) {
            recent_albums.push(Card { kind: CardKind::Album, title: tr.album.clone(), sub: artist.clone(), art: library::cover_url(&tr.cover).unwrap_or_default(), key: tr.album.clone(), key2: artist, station: None });
        }
    }
    recent_albums.truncate(20);
    let added_shelf = |cards: &[Card]| Block::Shelf { title: t("plugin.music.home.added").into(), cards: cards.iter().take(20).cloned().collect(), first: 0, shape: Shape::Square };
    if !recent_albums.is_empty() {
        blocks.push(Block::Shelf { title: t("plugin.music.view.recent").into(), cards: recent_albums.clone(), first: 0, shape: Shape::Square });
    } else if !added.is_empty() {
        blocks.push(added_shelf(&added));
    }
    if !m.stations.is_empty() {
        let country = radio_country(m);
        let title = if country.is_empty() { format!("{} · {}", t("plugin.music.section.radio"), t("plugin.music.radio.worldwide")) } else { i18n::tf("plugin.music.home.stations", &[("country", &country)]) };
        blocks.push(Block::Shelf { title, cards: m.stations.iter().map(station_card).collect(), first: 0, shape: Shape::Round });
    }
    if m.dtracks.len() > 5 {
        blocks.push(Block::Shelf { title: t("plugin.music.discover.trending").into(), cards: m.dtracks.iter().skip(5).map(dtrack_card).collect(), first: 0, shape: Shape::Square });
    }
    if !recent_albums.is_empty() && !added.is_empty() {
        blocks.push(added_shelf(&added));
    }
    if blocks.is_empty() {
        if m.waiting.is_empty() && added.is_empty() {
            blocks.push(status("ui/music", t("plugin.music.empty.library"), t("plugin.music.empty.libraryHint")));
        } else if m.waiting.is_empty() {
            blocks.push(status("ui/music", t("plugin.music.home.empty"), t("plugin.music.error.tryAgain")));
        } else {
            blocks.push(busy());
        }
    }
    // Keep the shelves where they were paged to.
    for (b, old) in blocks.iter_mut().zip(m.blocks.iter()) {
        if let (Block::Shelf { title, first, .. }, Block::Shelf { title: t0, first: f0, .. }) = (b, old) {
            if title == t0 {
                *first = *f0;
            }
        }
    }
    m.blocks = blocks;
}

// ---------- library ----------

/// The head of a page with no picture.
fn page(eyebrow: &str, title: impl Into<String>, meta: impl Into<String>, acts: Vec<Act>) -> Block {
    Block::Page { art: String::new(), eyebrow: eyebrow.into(), title: title.into(), meta: meta.into(), acts }
}

/// The head of a view of the library.
fn view_head(m: &Music, meta: String, plays: bool) -> Block {
    let title = crate::LIB_VIEWS.iter().find(|v| v.0 == m.saved.lib).map_or("", |v| t(v.2));
    let acts = if plays { vec![Act::PlayAll, Act::ShuffleAll, Act::Rescan] } else { vec![Act::Rescan] };
    page(t("plugin.music.section.library"), title, meta, acts)
}

fn library_view(m: &mut Music) {
    let db = &m.db;
    let mut b = Vec::new();
    let summary = library::summary(db, USER).unwrap_or(Value::Null);
    let total = summary["tracks"].as_i64().unwrap_or(0);
    if total == 0 && !matches!(m.saved.lib, LibView::Playlists | LibView::Recent) {
        b.push(view_head(m, String::new(), false));
        b.push(status("ui/music", t("plugin.music.empty.library"), t("plugin.music.empty.libraryHint")));
        m.blocks = b;
        return;
    }
    match m.saved.lib {
        LibView::Albums => {
            let v = library::albums(db, USER, &AlbumFilter::default()).unwrap_or(Value::Null);
            let cards: Vec<Card> = v.as_array().map(|a| a.iter().map(album_card).collect()).unwrap_or_default();
            b.push(view_head(m, plural("plugin.music.meta.albums", cards.len() as i64), false));
            b.push(Block::Grid { cards, shape: Shape::Square });
        }
        LibView::Artists => {
            let v = library::artists(db, USER, None).unwrap_or(Value::Null);
            let cards: Vec<Card> = v
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|x| {
                            let name = x["name"].as_str().unwrap_or("").to_string();
                            Card { kind: CardKind::Artist, title: if name.is_empty() { unknown_artist() } else { name.clone() }, sub: plural("plugin.music.meta.albums", x["albums"].as_i64().unwrap_or(0)), art: x["cover_url"].as_str().unwrap_or("").into(), key: name, key2: String::new(), station: None }
                        })
                        .collect()
                })
                .unwrap_or_default();
            b.push(view_head(m, String::new(), false));
            b.push(Block::Grid { cards, shape: Shape::Round });
        }
        LibView::Songs => {
            let list = library::tracks(db, USER, &TrackFilter { sort: Some("title".into()), limit: Some(5000), ..Default::default() }).unwrap_or_default();
            b.push(view_head(m, plural("plugin.music.meta.tracks", list.len() as i64), true));
            b.push(Block::Songs { list: songs(list), playlist: None, one: false });
        }
        LibView::Genres => {
            let v = library::genres(db, USER).unwrap_or(Value::Null);
            let cards: Vec<Card> = v
                .as_array()
                .map(|a| a.iter().map(|x| Card { kind: CardKind::Genre, title: x["name"].as_str().unwrap_or("").into(), sub: plural("plugin.music.meta.tracks", x["tracks"].as_i64().unwrap_or(0)), art: x["cover_url"].as_str().unwrap_or("").into(), key: x["name"].as_str().unwrap_or("").into(), key2: String::new(), station: None }).collect())
                .unwrap_or_default();
            b.push(view_head(m, String::new(), false));
            if cards.is_empty() {
                b.push(status("ui/list", t("plugin.music.empty.genres"), ""));
            } else {
                b.push(Block::Grid { cards, shape: Shape::Square });
            }
        }
        LibView::Folders => {
            let v = library::folder_view(db, USER, &m.home, None).unwrap_or(Value::Null);
            b.push(view_head(m, plural("plugin.music.meta.tracks", total), false));
            b.push(Block::Folders(folders_of(&v)));
        }
        LibView::Playlists => {
            let v = store::playlists(db, USER).unwrap_or(Value::Null);
            let cards: Vec<Card> = v
                .as_array()
                .map(|a| a.iter().map(|x| Card { kind: CardKind::Playlist, title: x["name"].as_str().unwrap_or("").into(), sub: plural("plugin.music.meta.tracks", x["tracks"].as_i64().unwrap_or(0)), art: x["cover_url"].as_str().unwrap_or("").into(), key: x["id"].as_str().unwrap_or("").into(), key2: String::new(), station: None }).collect())
                .unwrap_or_default();
            b.push(view_head(m, plural("plugin.music.meta.playlists", cards.len() as i64), false));
            if cards.is_empty() {
                b.push(status("ui/list-ordered", t("plugin.music.empty.playlists"), t("plugin.music.empty.playlistsHint")));
            } else {
                b.push(Block::Grid { cards, shape: Shape::Square });
            }
        }
        LibView::Favorites => {
            let list = library::tracks(db, USER, &TrackFilter { favorites: Some(true), limit: Some(5000), ..Default::default() }).unwrap_or_default();
            b.push(view_head(m, plural("plugin.music.meta.tracks", list.len() as i64), !list.is_empty()));
            if list.is_empty() {
                b.push(status("ui/heart", t("plugin.music.empty.favorites"), t("plugin.music.empty.favoritesHint")));
            } else {
                b.push(Block::Songs { list: songs(list), playlist: None, one: false });
            }
        }
        LibView::Recent => {
            let list = library::recent(db, USER, 200).unwrap_or_default();
            b.push(view_head(m, plural("plugin.music.meta.tracks", list.len() as i64), !list.is_empty()));
            if list.is_empty() {
                b.push(status("ui/history", t("plugin.music.empty.recent"), ""));
            } else {
                b.push(Block::Songs { list: songs(list), playlist: None, one: false });
            }
        }
    }
    m.blocks = b;
}

fn folders_of(v: &Value) -> Vec<(String, String, i64)> {
    v["folders"].as_array().map(|a| a.iter().map(|f| (f["path"].as_str().unwrap_or("").to_string(), f["name"].as_str().unwrap_or("").to_string(), f["tracks"].as_i64().unwrap_or(-1))).collect()).unwrap_or_default()
}

fn detail(m: &mut Music, d: &Detail) {
    let db = &m.db;
    let mut b = Vec::new();
    match d {
        Detail::Album { name, artist } => {
            let list = library::album_tracks(db, USER, name, Some(artist.as_str()).filter(|a| !a.is_empty())).unwrap_or_default();
            let art = list.iter().find(|t| !t.cover.is_empty()).and_then(|t| library::cover_url(&t.cover)).unwrap_or_default();
            let year = list.iter().map(|t| t.year).max().unwrap_or(0);
            let dur: i64 = list.iter().map(|t| t.duration_ms).sum();
            let mut meta = vec![if artist.is_empty() { unknown_artist() } else { artist.clone() }];
            let eyebrow = if year > 0 { format!("{} · {year}", t("lite.music.album")) } else { t("lite.music.album").to_string() };
            meta.push(plural("plugin.music.meta.tracks", list.len() as i64));
            meta.push(long_duration(dur));
            b.push(Block::Page { art, eyebrow, title: if name.is_empty() { unknown_album() } else { name.clone() }, meta: meta.join(" · "), acts: vec![Act::PlayAll, Act::ShuffleAll, Act::Favorite, Act::PageMore] });
            let one = list.iter().all(|t| t.artist == *artist || t.artist.is_empty());
            let similar = similar(db, name, artist, list.iter().map(|t| t.genre.as_str()).find(|g| !g.is_empty()).unwrap_or(""));
            b.push(Block::Songs { list: songs(list), playlist: None, one });
            if !similar.is_empty() {
                b.push(Block::Shelf { title: t("lite.music.similar").into(), cards: similar, first: 0, shape: Shape::Square });
            }
        }
        Detail::Artist(name) => {
            let albums = library::albums(db, USER, &AlbumFilter { artist: Some(name.clone()), sort: Some("year".into()), ..Default::default() }).unwrap_or(Value::Null);
            let cards: Vec<Card> = albums.as_array().map(|a| a.iter().map(album_card).collect()).unwrap_or_default();
            let list = library::tracks(db, USER, &TrackFilter { artist: Some(name.clone()), sort: Some("album".into()), limit: Some(5000), ..Default::default() }).unwrap_or_default();
            let art = cards.first().map(|c| c.art.clone()).unwrap_or_default();
            let meta = format!("{} · {}", plural("plugin.music.meta.albums", cards.len() as i64), plural("plugin.music.meta.tracks", list.len() as i64));
            b.push(Block::Page { art, eyebrow: t("plugin.music.view.artists").into(), title: if name.is_empty() { unknown_artist() } else { name.clone() }, meta, acts: vec![Act::PlayAll, Act::ShuffleAll, Act::PageMore] });
            if !cards.is_empty() {
                b.push(Block::Title(t("plugin.music.view.albums").into()));
                b.push(Block::Grid { cards, shape: Shape::Square });
            }
            b.push(Block::Title(t("plugin.music.view.songs").into()));
            b.push(Block::Songs { list: songs(list), playlist: None, one: false });
        }
        Detail::Genre(name) => {
            let albums = library::albums(db, USER, &AlbumFilter { genre: Some(name.clone()), ..Default::default() }).unwrap_or(Value::Null);
            let cards: Vec<Card> = albums.as_array().map(|a| a.iter().map(album_card).collect()).unwrap_or_default();
            let list = library::tracks(db, USER, &TrackFilter { genre: Some(name.clone()), limit: Some(5000), ..Default::default() }).unwrap_or_default();
            let art = cards.first().map(|c| c.art.clone()).unwrap_or_default();
            b.push(Block::Page { art, eyebrow: t("plugin.music.view.genres").into(), title: name.clone(), meta: plural("plugin.music.meta.tracks", list.len() as i64), acts: vec![Act::PlayAll, Act::ShuffleAll, Act::PageMore] });
            if !cards.is_empty() {
                b.push(Block::Title(t("plugin.music.view.albums").into()));
                b.push(Block::Grid { cards, shape: Shape::Square });
            }
            b.push(Block::Title(t("plugin.music.view.songs").into()));
            b.push(Block::Songs { list: songs(list), playlist: None, one: false });
        }
        Detail::Playlist { id, name } => {
            let list = store::playlist_tracks(db, USER, id).unwrap_or_default();
            let art = list.iter().find(|t| !t.cover.is_empty()).and_then(|t| library::cover_url(&t.cover)).unwrap_or_default();
            let dur: i64 = list.iter().map(|t| t.duration_ms).sum();
            let meta = format!("{} · {}", plural("plugin.music.meta.tracks", list.len() as i64), long_duration(dur));
            let mut acts = if list.is_empty() { Vec::new() } else { vec![Act::PlayAll, Act::ShuffleAll] };
            acts.extend([Act::RenamePlaylist, Act::DeletePlaylist]);
            b.push(Block::Page { art, eyebrow: t("plugin.music.view.playlists").into(), title: name.clone(), meta, acts });
            if list.is_empty() {
                b.push(status("ui/list-ordered", t("plugin.music.empty.playlist"), t("plugin.music.empty.playlistsHint")));
            } else {
                b.push(Block::Songs { list: songs(list), playlist: Some(id.clone()), one: false });
            }
        }
        Detail::Folder(path) => {
            let v = library::folder_view(db, USER, &m.home, Some(path)).unwrap_or(Value::Null);
            let folders = folders_of(&v);
            let list: Vec<Song> = v["tracks"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|x| Song {
                            id: x["id"].as_str().unwrap_or("").into(),
                            title: x["title"].as_str().filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| file_name(x["path"].as_str().unwrap_or(""))),
                            artist: x["artist"].as_str().unwrap_or("").into(),
                            album: x["album"].as_str().unwrap_or("").into(),
                            album_artist: x["album_artist"].as_str().unwrap_or("").into(),
                            dur_ms: x["duration_ms"].as_i64().unwrap_or(0),
                            fav: x["favorite"].as_bool().unwrap_or(false),
                            ..Song::default()
                        })
                        .collect()
                })
                .unwrap_or_default();
            let title = v["display"].as_str().unwrap_or(path).to_string();
            let acts = if list.is_empty() { Vec::new() } else { vec![Act::PlayAll, Act::ShuffleAll] };
            b.push(page(t("plugin.music.view.folders"), title, plural("plugin.music.meta.tracks", list.len() as i64), acts));
            if !folders.is_empty() {
                b.push(Block::Folders(folders));
            }
            if !list.is_empty() {
                b.push(Block::Songs { list, playlist: None, one: false });
            } else if v["folders"].as_array().is_none_or(|a| a.is_empty()) {
                b.push(status("ui/folder", t("plugin.music.empty.folder"), ""));
            }
        }
        Detail::Collection { id, title } => {
            b.push(page(t("plugin.music.section.discover"), title.clone(), "", Vec::new()));
            b.push(busy());
            m.blocks = b;
            ask(m, Job::Collection(id.clone()));
            return;
        }
    }
    m.blocks = b;
}

fn search(m: &mut Music) {
    let v = library::search(&m.db, USER, &m.home, &m.query, 200).unwrap_or(Value::Null);
    let mut b = vec![page(t("plugin.music.section.library"), i18n::tf("plugin.music.search.results", &[("q", &m.query)]), "", Vec::new())];
    if let Some(a) = v["artists"].as_array().filter(|a| !a.is_empty()) {
        let cards = a.iter().map(|x| Card { kind: CardKind::Artist, title: x["name"].as_str().unwrap_or("").into(), sub: plural("plugin.music.meta.albums", x["albums"].as_i64().unwrap_or(0)), art: x["cover_url"].as_str().unwrap_or("").into(), key: x["name"].as_str().unwrap_or("").into(), key2: String::new(), station: None }).collect();
        b.push(Block::Shelf { title: t("plugin.music.view.artists").into(), cards, first: 0, shape: Shape::Round });
    }
    if let Some(a) = v["albums"].as_array().filter(|a| !a.is_empty()) {
        b.push(Block::Shelf { title: t("plugin.music.view.albums").into(), cards: a.iter().map(album_card).collect(), first: 0, shape: Shape::Square });
    }
    let list: Vec<Song> = v["tracks"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| Song {
                    id: x["id"].as_str().unwrap_or("").into(),
                    title: x["title"].as_str().unwrap_or("").into(),
                    artist: x["artist"].as_str().unwrap_or("").into(),
                    album: x["album"].as_str().unwrap_or("").into(),
                    album_artist: x["album_artist"].as_str().unwrap_or("").into(),
                    dur_ms: x["duration_ms"].as_i64().unwrap_or(0),
                    fav: x["favorite"].as_bool().unwrap_or(false),
                    ..Song::default()
                })
                .collect()
        })
        .unwrap_or_default();
    if !list.is_empty() {
        b.push(Block::Title(t("plugin.music.view.songs").into()));
        b.push(Block::Songs { list, playlist: None, one: false });
    }
    if b.len() == 1 {
        b.push(status("ui/search", i18n::tf("plugin.music.empty.noMatch", &[("q", &m.query)]), ""));
    }
    m.blocks = b;
}

// ---------- radio ----------

fn radio_query(m: &Music, offset: u32) -> RadioQ {
    if !m.query.is_empty() {
        return RadioQ { name: m.query.clone(), limit: RADIO_PAGE, offset, ..Default::default() };
    }
    let r = &m.saved.radio;
    RadioQ { tag: r.tag.as_deref().map(tag_query).unwrap_or("").to_string(), countrycode: radio_country(m), limit: RADIO_PAGE, offset, ..Default::default() }
}

/// The head of Radio and Discover: the section, or what is searched in it.
fn section_head(m: &Music, section: &'static str, meta: String) -> Block {
    if m.query.is_empty() {
        page(t("plugin.music.title"), section, meta, Vec::new())
    } else {
        page(section, i18n::tf("plugin.music.search.results", &[("q", &m.query)]), "", Vec::new())
    }
}

/// Radio's one chip row: the country and the lists. The genres are tags
/// ([`tag_groups`]).
fn radio_chips(m: &Music) -> Vec<Block> {
    let r = &m.saved.radio;
    let mut row = Vec::new();
    let popular = r.list == RadioList::Popular;
    if popular {
        let c = radio_country(m);
        row.push(Chip { icon: Some(icons::pin), menu: true, ..Chip::new(if c.is_empty() { t("plugin.music.radio.worldwide").to_string() } else { c }, false, ChipAct::Country) });
    }
    let lists = [(RadioList::Popular, "plugin.music.radio.popular"), (RadioList::Favorites, "plugin.music.view.favorites"), (RadioList::Recent, "plugin.music.view.recent")];
    row.extend(lists.iter().map(|(l, k)| Chip::new(t(k), r.list == *l && m.query.is_empty() && !(popular && *l == RadioList::Popular && r.tag.is_some()), ChipAct::RadioList(*l))));
    let what = r.tag.as_deref().filter(|_| popular).map(tag_label).unwrap_or_default();
    vec![section_head(m, t("plugin.music.section.radio"), what), Block::Chips(row)]
}

fn radio(m: &mut Music, offset: u32) {
    m.radio_offset = offset;
    m.stations.clear();
    let list = m.saved.radio.list;
    if m.query.is_empty() && list != RadioList::Popular {
        let v = store::stations(&m.db, USER, if list == RadioList::Favorites { "favorites" } else { "recent" }, 200).unwrap_or(Value::Null);
        m.stations = v.as_array().map(|a| a.iter().map(station_of).collect()).unwrap_or_default();
        build_radio(m, false);
        return;
    }
    build_radio(m, true);
    let q = radio_query(m, offset);
    ask(m, Job::Radio(q));
}

fn build_radio(m: &mut Music, waiting: bool) {
    let mut b = radio_chips(m);
    if !m.stations.is_empty() {
        b.push(Block::Grid { cards: m.stations.iter().map(station_card).collect(), shape: Shape::Round });
    }
    if waiting {
        b.push(busy());
    } else if m.stations.is_empty() {
        let (title, body) = match (m.saved.radio.list, m.query.is_empty()) {
            (RadioList::Favorites, true) => (t("plugin.music.empty.stationFavorites"), t("plugin.music.empty.stationFavoritesHint")),
            (RadioList::Recent, true) => (t("plugin.music.empty.recentStations"), ""),
            _ => (t("plugin.music.empty.noStations"), ""),
        };
        b.push(status("ui/broadcast", title, body));
    } else if m.saved.radio.list == RadioList::Popular && m.stations.len() as u32 >= m.radio_offset + RADIO_PAGE {
        b.push(Block::More);
    }
    m.blocks = b;
}

// ---------- discover ----------

/// Discover's one chip row: the source (a menu), then its views. The genres
/// and moods are tags ([`tag_groups`]).
fn discover_chips(m: &Music) -> Vec<Block> {
    let src = Source::parse(&m.saved.discover.source).unwrap_or(Source::Audius).name();
    vec![section_head(m, t("plugin.music.section.discover"), src.to_string()), Block::Chips(discover_row(&m.saved.discover, !m.query.is_empty()))]
}

fn discover_row(d: &crate::DiscoverState, searching: bool) -> Vec<Chip> {
    let mut row = Vec::new();
    let src = Source::parse(&d.source).unwrap_or(Source::Audius);
    row.push(Chip { icon: Some(source_icon(src.key())), menu: true, ..Chip::new(src.name(), false, ChipAct::Source) });
    for (id, key) in discover_views(&d.source) {
        row.push(Chip::new(t(key), d.view == *id && !searching, ChipAct::DView(id)));
    }
    row
}

/// A Discover source's icon (LiteAura's `DISCOVER_SOURCES`).
pub fn source_icon(key: &str) -> IconFn {
    match key {
        "archive" => icons::archive,
        "jamendo" => icons::star,
        _ => icons::music,
    }
}

/// The view chips of a row folded into one with a menu, or (`on` false) back
/// as they were: a narrow window keeps one line for them and the tags.
pub fn fold(row: Vec<Chip>, on: bool) -> Vec<Chip> {
    let (mut keep, views): (Vec<Chip>, Vec<Chip>) = row
        .into_iter()
        .flat_map(|c| match c.act {
            ChipAct::Views(list) => list,
            _ => vec![c],
        })
        .partition(|c| c.menu);
    if on && views.len() > 1 {
        let label = views.iter().find(|c| c.on).unwrap_or(&views[0]).label.clone();
        keep.push(Chip { menu: true, ..Chip::new(label, false, ChipAct::Views(views)) });
    } else {
        keep.extend(views);
    }
    keep
}

// ---------- tags ----------

/// Whether the page shown takes tags: the home, Discover and Radio.
pub fn takes_tags(m: &Music) -> bool {
    m.saved.section != Section::Library && m.trail.is_empty()
}

fn genre_tag(g: &str) -> Tag {
    Tag::new(format!("genre:{g}"), genre_label(g), "ui/music")
}

fn mood_tag(x: &str) -> Tag {
    Tag::new(format!("mood:{x}"), mood_label(x), "ui/smile")
}

fn radio_tag(x: &str) -> Tag {
    Tag::new(format!("radio:{x}"), tag_label(x), "ui/broadcast")
}

/// The menu of the tags button on a section: Radio's genres, else Discover's
/// genres and moods.
pub fn tag_groups(s: Section) -> Vec<TagGroup> {
    if s == Section::Radio {
        return vec![TagGroup::new(t("plugin.music.view.genres"), RADIO_TAGS.iter().map(|x| radio_tag(x)).collect())];
    }
    vec![
        TagGroup::new(t("plugin.music.view.genres"), GENRES.iter().map(|g| genre_tag(g)).collect()),
        TagGroup::new(t("plugin.music.discover.moods"), MOODS.iter().map(|x| mood_tag(x)).collect()),
    ]
}

/// The tags in use on the page shown.
pub fn active_tags(m: &Music) -> Vec<Tag> {
    if !m.query.is_empty() {
        let t = Tag::saved(&m.query);
        return if m.tags.pins.has(&t.id) { vec![t] } else { Vec::new() };
    }
    match m.saved.section {
        Section::Radio if m.saved.radio.list == RadioList::Popular => m.saved.radio.tag.iter().map(|x| radio_tag(x)).collect(),
        Section::Discover => {
            let d = &m.saved.discover;
            let (genres, moods) = discover_filters(&d.source, &d.view);
            d.genre.iter().filter(|_| genres).map(|g| genre_tag(g)).chain(d.mood.iter().filter(|_| moods).map(|x| mood_tag(x))).collect()
        }
        _ => Vec::new(),
    }
}

/// Puts a tag to use (`on`) or takes it out; the caller shows the section
/// returned.
pub fn use_tag(m: &mut Music, id: &str, on: bool) -> Option<Section> {
    let (kind, v) = id.split_once(':')?;
    let set = on.then(|| v.to_string());
    if kind == "radio" {
        m.saved.radio.list = RadioList::Popular;
        m.saved.radio.tag = set;
        return Some(Section::Radio);
    }
    let from_home = m.saved.section != Section::Discover;
    let d = &mut m.saved.discover;
    let (genres, moods) = discover_filters(&d.source, &d.view);
    if on && (from_home || !(if kind == "mood" { moods } else { genres })) {
        *d = crate::DiscoverState { source: "audius".into(), view: "trending".into(), genre: None, mood: None };
    }
    match kind {
        "genre" => d.genre = set,
        "mood" => d.mood = set,
        _ => return None,
    }
    Some(Section::Discover)
}

fn discover_page(m: &mut Music, offset: usize) {
    m.disc_offset = offset;
    m.dtracks.clear();
    m.dcolls.clear();
    build_discover(m, true);
    let (s, q) = discover_query(m, offset, DISCOVER_PAGE);
    ask(m, Job::Discover(s, q));
}

fn build_discover(m: &mut Music, waiting: bool) {
    let mut b = discover_chips(m);
    if !m.dcolls.is_empty() {
        b.push(Block::Grid { cards: m.dcolls.iter().map(dcoll_card).collect(), shape: Shape::Square });
    }
    if !m.dtracks.is_empty() {
        b.push(Block::Grid { cards: m.dtracks.iter().map(dtrack_card).collect(), shape: Shape::Square });
    }
    if waiting {
        b.push(busy());
    } else if m.dtracks.is_empty() && m.dcolls.is_empty() {
        b.push(status("ui/search", if m.query.is_empty() { t("plugin.music.discover.empty").to_string() } else { i18n::tf("plugin.music.empty.noMatch", &[("q", &m.query)]) }, ""));
    } else if m.dtracks.len() + m.dcolls.len() >= m.disc_offset + DISCOVER_PAGE.min(24) {
        b.push(Block::More);
    }
    m.blocks = b;
}

/// A network answer for the page shown.
pub fn answer(m: &mut Music, d: Done) {
    let home = m.saved.section == Section::Home && m.trail.is_empty() && m.query.is_empty();
    match d {
        Done::Radio(r) => {
            let failed = r.is_err();
            m.stations.extend(r.unwrap_or_default());
            if home {
                build_home(m);
            } else if failed && m.stations.is_empty() {
                let mut b = radio_chips(m);
                b.push(status("ui/warning", t("plugin.music.error.radio"), t("plugin.music.error.tryAgain")));
                m.blocks = b;
            } else {
                build_radio(m, false);
            }
        }
        Done::Discover(r) => {
            let failed = r.is_err();
            if let Ok(Page { tracks, collections, .. }) = r {
                m.dtracks.extend(tracks);
                m.dcolls.extend(collections);
            }
            if home {
                build_home(m);
            } else if failed && m.dtracks.is_empty() && m.dcolls.is_empty() {
                let mut b = discover_chips(m);
                b.push(status("ui/warning", t("plugin.music.error.discover"), t("plugin.music.error.tryAgain")));
                m.blocks = b;
            } else {
                build_discover(m, false);
            }
        }
        Done::Collection(r) => {
            m.blocks.retain(|b| !matches!(b, Block::Status { .. }));
            match r {
                Ok((c, tracks)) => {
                    let meta = [c.artist.clone(), c.year.clone(), plural("plugin.music.meta.tracks", tracks.len() as i64), discover::license_name(&c.license_url).map(|n| i18n::tf("plugin.music.discover.licence", &[("name", &n)])).unwrap_or_default()]
                        .into_iter()
                        .filter(|x| !x.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ");
                    if let Some(Block::Page { art, meta: mm, acts, title, .. }) = m.blocks.first_mut() {
                        *art = c.artwork.clone();
                        *mm = meta;
                        *title = c.title.clone();
                        *acts = vec![Act::PlayAll, Act::ShuffleAll, Act::PageMore];
                    }
                    m.dtracks = tracks.clone();
                    m.blocks.push(Block::Songs { list: tracks.iter().map(Song::of_discover).collect(), playlist: None, one: false });
                }
                Err(_) => m.blocks.push(status("ui/warning", t("plugin.music.error.load"), t("plugin.music.error.tryAgain"))),
            }
        }
        Done::Resolved(..) | Done::Downloaded(_) => {}
    }
}

/// Albums near one: the artist's others, then those of its genre.
fn similar(db: &lite_compat::Db, name: &str, artist: &str, genre: &str) -> Vec<Card> {
    let of = |f: AlbumFilter| -> Vec<Card> { library::albums(db, USER, &f).ok().and_then(|v| v.as_array().map(|a| a.iter().map(album_card).collect())).unwrap_or_default() };
    let mut out: Vec<Card> = Vec::new();
    if !artist.is_empty() {
        out = of(AlbumFilter { artist: Some(artist.into()), sort: Some("year".into()), limit: Some(13), ..Default::default() });
    }
    if !genre.is_empty() && out.len() < 12 {
        out.extend(of(AlbumFilter { genre: Some(genre.into()), limit: Some(24), ..Default::default() }));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|c| !(c.key == name && c.key2 == artist) && seen.insert((c.key.clone(), c.key2.clone())));
    out.truncate(12);
    out
}

/// The favourite flag of songs shown, after a change.
pub fn set_fav(m: &mut Music, ids: &[String], on: bool) {
    for b in &mut m.blocks {
        if let Block::Songs { list, .. } | Block::Hero { songs: list, .. } = b {
            for s in list.iter_mut().filter(|s| ids.contains(&s.id)) {
                s.fav = on;
            }
        }
    }
}

/// Every song id of a songs block (for Play all).
pub fn block_songs(m: &Music, block: usize) -> Option<(&[Song], bool)> {
    match m.blocks.get(block) {
        Some(Block::Songs { list, .. } | Block::Hero { songs: list, .. }) => Some((list, list.first().is_some_and(|s| s.discover))),
        _ => None,
    }
}

/// The songs a page's Play all plays: its first songs block.
pub fn page_songs(m: &Music) -> Option<(Vec<String>, bool)> {
    m.blocks.iter().find_map(|b| match b {
        Block::Songs { list, .. } => Some((list.iter().map(|s| s.id.clone()).collect(), list.first().is_some_and(|s| s.discover))),
        _ => None,
    })
}

/// Whether every song of the page is a favourite.
pub fn all_fav(m: &Music) -> bool {
    m.blocks.iter().find_map(|b| if let Block::Songs { list, .. } = b { Some(!list.is_empty() && list.iter().all(|s| s.fav)) } else { None }).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(61.4), "1:01");
        assert_eq!(clock(3725.0), "1:02:05");
    }

    #[test]
    fn filters_per_source() {
        assert_eq!(discover_filters("archive", "live"), (true, false));
        assert_eq!(discover_filters("audius", "playlists"), (false, false));
        assert_eq!(discover_filters("jamendo", "trending"), (true, true));
    }

    #[test]
    fn discover_keeps_one_row_the_source_and_its_views() {
        let st = |source: &str, view: &str| crate::DiscoverState { source: source.into(), view: view.into(), genre: Some("jazz".into()), mood: Some("happy".into()) };
        let acts = |row: Vec<Chip>| row.into_iter().map(|c| c.act).collect::<Vec<_>>();
        assert_eq!(acts(discover_row(&st("audius", "trending"), false)), [ChipAct::Source, ChipAct::DView("trending"), ChipAct::DView("playlists")]);
        assert_eq!(acts(discover_row(&st("archive", "live"), false)).len(), 5);
    }

    #[test]
    fn a_folded_row_comes_back() {
        let d = crate::DiscoverState::default();
        let row = discover_row(&d, false);
        let folded = fold(row.clone(), true);
        assert_eq!(folded.len(), 2);
        assert!(folded[1].menu);
        assert_eq!(fold(folded.clone(), true), folded);
        assert_eq!(fold(folded, false), row);
    }

    #[test]
    fn every_tag_is_in_the_menu_once() {
        let ids: Vec<String> = [Section::Radio, Section::Home].into_iter().flat_map(tag_groups).flat_map(|g| g.tags).map(|t| t.id).collect();
        assert_eq!(ids.len(), RADIO_TAGS.len() + GENRES.len() + MOODS.len());
        assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), ids.len());
    }

    #[test]
    fn radio_tags_map_to_queries() {
        assert_eq!(tag_query("hiphop"), "hip hop");
        assert_eq!(tag_query("rock"), "rock");
    }
}
