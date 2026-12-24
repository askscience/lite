//! What a page shows, as a column of blocks (chips, a banner, shelves, a
//! grid of cards, folders, a status), built from the store on the UI thread
//! (SQLite answers in milliseconds) or from the network worker's answers
//! (YouTube, the free sources). Painting and layout read the blocks;
//! nothing here draws.

use lite_ui::i18n;
use lite_ui::media::{HeroItem, Shape};
use lite_ui::pinned::{TagGroup, Tag};
use lite_videos_core::discover::youtube::{self, VideoResult};
use lite_videos_core::discover::{self, DVideo, Page, Query, Source};
use lite_videos_core::library::{self, Filter, Item};
use lite_videos_core::store;
use serde_json::Value;

use crate::net::{Done, Job, YtShelf};
use crate::player::clock;
use crate::{t, Act, Detail, LibView, Section, Videos, DISCOVER_PAGE, USER};

/// What a card stands for.
#[derive(Clone, Debug)]
pub enum Payload {
    Item(Box<Item>),
    Disc(Box<DVideo>),
    Yt(Box<VideoResult>),
    Show(String),
    List { id: String, name: String, later: bool },
    NewList,
}

#[derive(Clone, Debug)]
pub struct Card {
    pub title: String,
    pub sub: String,
    /// An image URL, a `video:<path>` (a frame of the file) or empty.
    pub art: String,
    /// The part watched (0 to 1), drawn along the picture's bottom.
    pub progress: f32,
    /// A duration in the picture's corner.
    pub badge: String,
    pub data: Payload,
}

impl Card {
    pub fn icon(&self) -> &'static str {
        match &self.data {
            Payload::Show(_) => "ui/layers",
            Payload::List { .. } => "ui/list-ordered",
            Payload::NewList => "ui/plus",
            Payload::Yt(_) => "ui/youtube",
            _ => "ui/video",
        }
    }

    /// Plays (a video), as opposed to opening a page.
    pub fn playable(&self) -> bool {
        matches!(self.data, Payload::Item(_) | Payload::Disc(_) | Payload::Yt(_))
    }

    /// Whether it has a play button of its own: a press on it opens a page.
    pub fn plays(&self) -> bool {
        matches!(self.data, Payload::Show(_) | Payload::List { .. })
    }

    pub fn item(&self) -> Option<&Item> {
        match &self.data {
            Payload::Item(i) => Some(i),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChipAct {
    /// Opens the menu of Discover's sources.
    Source,
}

#[derive(Clone, Debug)]
pub struct Chip {
    pub label: String,
    pub on: bool,
    pub act: ChipAct,
    /// The chip opens a menu (a chevron after its label).
    pub menu: bool,
}

impl Chip {
    pub fn new(label: impl Into<String>, on: bool, act: ChipAct) -> Chip {
        Chip { label: label.into(), on, act, menu: false }
    }
}

#[derive(Clone, Debug)]
pub enum Block {
    Chips(Vec<Chip>),
    /// The home's head: its pictures and texts, one shown at a time (Play goes
    /// from the one shown through the rest of `cards`).
    Hero { items: Vec<(String, HeroItem)>, cards: Vec<Card> },
    Shelf { title: String, cards: Vec<Card>, first: usize, shape: Shape },
    Title(String),
    /// A detail page's head: its picture (or empty), a small line, its title, a line
    /// about it, its buttons.
    Page { art: String, eyebrow: String, title: String, meta: String, acts: Vec<Act> },
    Grid { cards: Vec<Card> },
    /// Sub-folders: path, name, videos.
    Folders(Vec<(String, String, i64)>),
    Status { icon: &'static str, title: String, body: String, busy: bool },
    More,
}

impl Block {
    /// The shape of its cards.
    pub fn shape(&self) -> Shape {
        if let Block::Shelf { shape, .. } = self { *shape } else { Shape::Wide }
    }
}

/// The sources of Discover, in the order of its menu.
pub const SOURCES: [Source; 7] = [Source::Youtube, Source::Archive, Source::Peertube, Source::Commons, Source::Nasa, Source::Ted, Source::Podcast];

pub fn source_icon(key: &str) -> &'static str {
    match key {
        "youtube" => "ui/youtube",
        "nasa" => "ui/rocket",
        "commons" => "ui/globe",
        "ted" => "ui/mic",
        "podcast" => "ui/broadcast",
        "peertube" => "ui/users",
        _ => "ui/video",
    }
}

fn status(icon: &'static str, title: impl Into<String>, body: impl Into<String>) -> Block {
    Block::Status { icon, title: title.into(), body: body.into(), busy: false }
}

fn busy() -> Block {
    Block::Status { icon: "ui/video", title: String::new(), body: String::new(), busy: true }
}

pub fn plural(key: &str, n: i64) -> String {
    i18n::tp(key, n, &[("n", &n.to_string())])
}

fn ask(m: &mut Videos, job: Job) {
    if let Some(n) = &mut m.net {
        let t = n.send(job);
        m.waiting.push(t);
    }
}

// ---------- cards ----------

/// A library video's picture: its stream's artwork, else a frame of the file.
pub fn item_art(it: &Item) -> String {
    if it.is_stream() {
        discover::safe_https(&it.artwork_url).unwrap_or_default()
    } else if it.path.is_empty() {
        String::new()
    } else {
        format!("video:{}", it.path)
    }
}

/// LiteAura's thumbnail route (`/api/videos/thumb/<id>?v=…`) as Lite's
/// picture of that video.
fn thumb_art(db: &lite_compat::Db, url: &str) -> String {
    if let Some(rest) = url.strip_prefix("/api/videos/thumb/") {
        let id = rest.split('?').next().unwrap_or("");
        return library::item(db, USER, id).ok().flatten().map(|i| item_art(&i)).unwrap_or_default();
    }
    discover::safe_https(url).unwrap_or_default()
}

pub fn episode_label(it: &Item) -> String {
    if it.season > 0 && it.episode > 0 {
        format!("S{:02}E{:02}", it.season, it.episode)
    } else if it.episode > 0 {
        i18n::tf("plugin.videos.meta.episode", &[("n", &it.episode.to_string())])
    } else {
        String::new()
    }
}

/// A video's name: its title, else "Episode n" in a show, else Untitled.
pub fn video_title(it: &Item) -> String {
    if !it.title.is_empty() {
        it.title.clone()
    } else if !it.show.is_empty() && it.episode > 0 {
        i18n::tf("plugin.videos.meta.episode", &[("n", &it.episode.to_string())])
    } else {
        t("plugin.videos.unknown.title").to_string()
    }
}

pub fn item_card(it: Item) -> Card {
    let title = video_title(&it);
    let sub = if !it.show.is_empty() {
        let ep = episode_label(&it);
        if ep.is_empty() { it.show.clone() } else { format!("{} · {ep}", it.show) }
    } else if !it.author.is_empty() {
        it.author.clone()
    } else if it.year > 0 {
        it.year.to_string()
    } else if it.watched {
        t("plugin.videos.meta.watched").to_string()
    } else {
        String::new()
    };
    let progress = if it.duration_ms > 0 && it.resume_ms() > 0 { (it.position_ms as f32 / it.duration_ms as f32).clamp(0.0, 1.0) } else { 0.0 };
    let badge = if it.duration_ms > 0 { clock(it.duration_ms as f64 / 1000.0) } else { String::new() };
    Card { title, sub, art: item_art(&it), progress, badge, data: Payload::Item(Box::new(it)) }
}

fn dvideo_card(d: &DVideo) -> Card {
    let src = Source::parse(&d.source).map(|s| s.name()).unwrap_or("");
    let sub = if d.author.is_empty() { src.to_string() } else { d.author.clone() };
    let badge = if d.duration_s > 0 { clock(d.duration_s as f64) } else { String::new() };
    Card { title: d.title.clone(), sub, art: discover::safe_https(&d.artwork).unwrap_or_default(), progress: 0.0, badge, data: Payload::Disc(Box::new(d.clone())) }
}

fn yt_card(v: &VideoResult) -> Card {
    Card { title: v.title.clone(), sub: v.channel.clone(), art: youtube_hi(v), progress: 0.0, badge: v.duration.clone(), data: Payload::Yt(Box::new(v.clone())) }
}

/// A sharper still than the search page's (the 16:9 `mqdefault`).
fn youtube_hi(v: &VideoResult) -> String {
    if youtube::valid_id(&v.video_id) {
        format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", v.video_id)
    } else {
        v.thumbnail()
    }
}

/// What is left of a video, when it was begun: "Restano 9 min".
fn left(it: &Item) -> Option<String> {
    let ms = it.duration_ms - it.resume_ms();
    (it.duration_ms > 0 && it.resume_ms() > 0 && ms > 0).then(|| i18n::tf("lite.videos.left", &[("n", &((ms + 59_999) / 60_000).to_string())]))
}

/// `a · b` with `b` going on the line: its first letter small.
fn joined(a: String, b: Option<String>) -> String {
    match b {
        None => a,
        Some(b) if a.is_empty() => b,
        Some(b) => {
            let mut c = b.chars();
            let first: String = c.next().map(|f| f.to_lowercase().collect()).unwrap_or_default();
            format!("{a} · {first}{}", c.as_str())
        }
    }
}

/// The episode as the head says it: "Episodio 3", with its season past the first.
fn episode(it: &Item) -> String {
    if it.show.is_empty() {
        String::new()
    } else if it.season <= 1 && it.episode > 0 {
        i18n::tf("plugin.videos.meta.episode", &[("n", &it.episode.to_string())])
    } else {
        episode_label(it)
    }
}

/// A video to go on with: its show's name, the episode and what is left.
fn begun_card(it: Item) -> Card {
    let sub = joined(episode(&it), left(&it));
    let title = if it.show.is_empty() { video_title(&it) } else { it.show.clone() };
    Card { title, sub, badge: String::new(), ..item_card(it) }
}

/// A video of the newest: the picture says the rest.
fn new_card(it: Item) -> Card {
    if !it.show.is_empty() {
        return Card { title: it.show.clone(), sub: episode(&it), badge: String::new(), ..item_card(it) };
    }
    let sub = if it.year > 0 { Some(it.year.to_string()) } else { None };
    let c = item_card(it);
    let sub = sub.unwrap_or_else(|| if c.sub.is_empty() { c.badge.clone() } else { c.sub.clone() });
    Card { sub, badge: String::new(), ..c }
}

/// The newest videos of the library, as standing pictures. The ones begun are in the
/// shelf over it.
fn added(m: &Videos) -> Option<Block> {
    let mut v = lib(m, "added", 24);
    v.retain(|it| it.resume_ms() <= 0);
    (!v.is_empty()).then(|| Block::Shelf { title: t("lite.videos.added").into(), cards: v.into_iter().map(new_card).collect(), first: 0, shape: Shape::Tall })
}

fn wide(title: String, cards: Vec<Card>) -> Block {
    Block::Shelf { title, cards, first: 0, shape: Shape::Wide }
}

fn items(list: Vec<Item>) -> Vec<Card> {
    list.into_iter().map(item_card).collect()
}

fn lib(m: &Videos, view: &str, limit: i64) -> Vec<Item> {
    library::list(&m.db, USER, &Filter { view: Some(view.into()), limit: Some(limit), ..Default::default() }).unwrap_or_default()
}

fn show_cards(m: &Videos, q: Option<&str>, recent_first: bool) -> Vec<Card> {
    let v = library::shows(&m.db, USER, q).unwrap_or(Value::Null);
    let mut list: Vec<Value> = v.as_array().cloned().unwrap_or_default();
    if recent_first {
        list.sort_by(|a, b| b["last_played"].as_str().unwrap_or("").cmp(a["last_played"].as_str().unwrap_or("")));
    }
    list.iter()
        .map(|s| {
            let eps = s["episodes"].as_i64().unwrap_or(0);
            let watched = s["watched"].as_i64().unwrap_or(0);
            Card {
                title: s["name"].as_str().unwrap_or("").to_string(),
                sub: plural("plugin.videos.meta.episodes", eps),
                art: thumb_art(&m.db, s["thumb_url"].as_str().unwrap_or("")),
                progress: if eps > 0 { (watched as f32 / eps as f32).min(1.0) } else { 0.0 },
                badge: String::new(),
                data: Payload::Show(s["name"].as_str().unwrap_or("").to_string()),
            }
        })
        .collect()
}

/// YouTube hits as the user's rows (stored on this thread: no network).
pub fn youtube_rows(m: &Videos, list: &[VideoResult]) -> Vec<Item> {
    let ids: Vec<String> = list.iter().filter_map(|v| discover::store(&m.db, USER, &v.dvideo()).ok()).collect();
    library::by_ids(&m.db, USER, &ids).unwrap_or_default()
}

/// Discover videos that carry their stream as rows; `None` when one has to
/// ask its source first.
pub fn discover_rows(m: &Videos, list: &[DVideo]) -> Option<Vec<Item>> {
    if list.iter().any(|d| d.stream_url.is_empty()) {
        return None;
    }
    let ids: Vec<String> = list.iter().filter_map(|d| discover::store(&m.db, USER, d).ok()).collect();
    Some(library::by_ids(&m.db, USER, &ids).unwrap_or_default())
}

// ---------- pages ----------

/// Builds the page shown (and asks the network for what it needs).
pub fn load(m: &mut Videos) {
    m.waiting.clear();
    m.blocks.clear();
    if let Some(d) = m.trail.last().cloned() {
        detail(m, &d);
        return;
    }
    match m.saved.section {
        Section::Home if m.query.is_empty() => home(m),
        Section::Home => home_search(m),
        Section::Library if m.saved.lib == LibView::Lists => lists(m),
        Section::Library if !m.query.is_empty() => library_search(m),
        Section::Library => library_view(m),
        Section::Discover => discover_page(m, 0),
    }
}

// ---------- home ----------

// ---------- tags ----------

/// Whether the page shown takes tags: the home and Discover, their searches
/// and topics.
pub fn takes_tags(m: &Videos) -> bool {
    matches!(m.saved.section, Section::Home | Section::Discover) && !m.playing_page() && m.trail.iter().all(|d| matches!(d, Detail::Topic(_)))
}

fn view_tag(src: Source, v: &str) -> Tag {
    let label = if src.views().len() > 1 { view_label(v) } else { src.name().to_string() };
    Tag::new(format!("view:{}/{v}", src.key()), label, source_icon(src.key()))
}

fn topic_tag(name: &str) -> Tag {
    let mut c = name.chars();
    let label = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    Tag::new(format!("topic:{name}"), label, "ui/youtube")
}

/// The menu of the tags button: YouTube's topics (the ranker's), then what
/// each free source offers.
pub fn tag_groups(topics: &[String]) -> Vec<TagGroup> {
    let mut out = Vec::new();
    if !topics.is_empty() {
        out.push(TagGroup::new("YouTube", topics.iter().map(|c| topic_tag(c)).collect()));
    }
    out.extend(SOURCES.iter().map(|s| TagGroup::new(s.name(), s.views().iter().map(|v| view_tag(*s, v)).collect())));
    out
}

/// The tag in use on the page shown: a topic, a view of Discover's source
/// that is not its first one, a search kept as a tag.
pub fn active_tags(m: &Videos) -> Vec<Tag> {
    if let Some(Detail::Topic(name)) = m.trail.last() {
        return vec![topic_tag(name)];
    }
    if !m.query.is_empty() {
        let t = Tag::saved(&m.query);
        return if m.tags.pins.has(&t.id) { vec![t] } else { Vec::new() };
    }
    if m.saved.section == Section::Discover {
        let src = source(m);
        let view = Query { view: m.saved.discover.view.clone(), ..Default::default() }.view_or(src.views());
        if src.views().first() != Some(&view) {
            return vec![view_tag(src, view)];
        }
    }
    Vec::new()
}

/// The home: in its head the video to go on with (else YouTube's picks, else
/// classic films), then shelves: the others begun, the newest of the library, two YouTube shelves, the shows, classic
/// films, video podcasts, the other YouTube shelves, space and TED. The
/// network parts come when they come; an empty shelf is left out.
fn home(m: &mut Videos) {
    m.yt_shelves.clear();
    m.home_disc.clear();
    ask(m, Job::YtHome);
    for (src, view) in [(Source::Archive, "films"), (Source::Podcast, "latest"), (Source::Nasa, "space"), (Source::Ted, "latest")] {
        ask(m, Job::Discover(src, Query { view: view.into(), limit: 16, ..Default::default() }));
    }
    // After the asks: with nothing of one's own yet the page says it is loading, not that it is empty.
    build_home(m);
}

fn yt_title(s: &YtShelf) -> String {
    match s.kind {
        "trending" => t("plugin.videos.home.trending").to_string(),
        "because" => i18n::tf("plugin.videos.home.because", &[("topic", &s.topic)]),
        _ => {
            let mut c = s.topic.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => t("plugin.videos.home.forYou").to_string(),
            }
        }
    }
}

fn disc_of<'a>(m: &'a Videos, key: &str) -> &'a [DVideo] {
    m.home_disc.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_slice()).unwrap_or(&[])
}

pub fn build_home(m: &mut Videos) {
    let mut blocks = Vec::new();
    let shelf = wide;
    // The head.
    let cont = lib(m, "continue", 16);
    let films = disc_of(m, "archive").to_vec();
    let begun = !cont.is_empty();
    if let Some(it) = cont.first() {
        let c = begun_card(it.clone());
        let item = HeroItem { kicker: t("plugin.videos.view.continue").into(), title: c.title, meta: c.sub, ..HeroItem::default() };
        blocks.push(Block::Hero { items: vec![(c.art, item)], cards: items(cont.clone()) });
    } else if let Some(first) = m.yt_shelves.first() {
        let cards: Vec<Card> = first.videos.iter().map(yt_card).collect();
        let items = first
            .videos
            .iter()
            .take(5)
            .map(|v| {
                let meta = [v.channel.as_str(), v.duration.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · ");
                (youtube_hi(v), HeroItem { kicker: t("plugin.videos.home.picked").into(), kicker_icon: "ui/youtube", title: v.title.clone(), meta })
            })
            .collect();
        blocks.push(Block::Hero { items, cards });
    } else if !films.is_empty() {
        let items = films
            .iter()
            .take(5)
            .map(|d| {
                let year = if d.year > 0 { d.year.to_string() } else { String::new() };
                let dur = if d.duration_s > 0 { clock(d.duration_s as f64) } else { String::new() };
                let meta = [d.author.as_str(), year.as_str(), dur.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · ");
                (discover::safe_https(&d.artwork).unwrap_or_default(), HeroItem { kicker: "Internet Archive".into(), kicker_icon: "ui/video", title: d.title.clone(), meta })
            })
            .collect();
        blocks.push(Block::Hero { items, cards: films.iter().map(dvideo_card).collect() });
    }
    if cont.len() > 1 {
        blocks.push(shelf(t("lite.videos.resume").into(), cont.into_iter().skip(1).map(begun_card).collect()));
    }
    blocks.extend(added(m));
    let yt_hero = !begun && !m.yt_shelves.is_empty();
    for (k, s) in m.yt_shelves.iter().enumerate().take(2) {
        let skip = if k == 0 && yt_hero { 5 } else { 0 };
        let cards: Vec<Card> = s.videos.iter().skip(skip).map(yt_card).collect();
        if !cards.is_empty() {
            blocks.push(shelf(yt_title(s), cards));
        }
    }
    let mut shows = show_cards(m, None, true);
    shows.truncate(16);
    if !shows.is_empty() {
        blocks.push(shelf(t("plugin.videos.view.shows").into(), shows));
    }
    let skip_films = if begun || yt_hero { 0 } else { 5 };
    let film_cards: Vec<Card> = films.iter().skip(skip_films).map(dvideo_card).collect();
    if !film_cards.is_empty() {
        blocks.push(shelf(t("plugin.videos.home.classics").into(), film_cards));
    }
    let pods = disc_of(m, "podcast");
    if !pods.is_empty() {
        blocks.push(shelf(t("plugin.videos.home.podcastsNew").into(), pods.iter().map(dvideo_card).collect()));
    }
    for s in m.yt_shelves.iter().skip(2) {
        blocks.push(shelf(yt_title(s), s.videos.iter().map(yt_card).collect()));
    }
    let nasa = disc_of(m, "nasa");
    if !nasa.is_empty() {
        blocks.push(shelf(t("plugin.videos.home.space").into(), nasa.iter().map(dvideo_card).collect()));
    }
    let ted = disc_of(m, "ted");
    if !ted.is_empty() {
        blocks.push(shelf(t("plugin.videos.home.ted").into(), ted.iter().map(dvideo_card).collect()));
    }
    if blocks.is_empty() {
        if m.waiting.is_empty() {
            blocks.push(status("ui/video", t("plugin.videos.home.empty"), t("plugin.videos.error.tryAgain")));
        } else {
            blocks.push(busy());
        }
    }
    // Keep the shelves where they were paged to.
    for b in blocks.iter_mut() {
        if let Block::Shelf { title, first, .. } = b {
            if let Some(f0) = m.blocks.iter().find_map(|o| match o {
                Block::Shelf { title: t0, first: f0, .. } if t0 == title => Some(*f0),
                _ => None,
            }) {
                *first = f0;
            }
        }
    }
    m.hero = m.hero.min(4);
    m.blocks = blocks;
}

/// The home's search: the user's videos first, then YouTube.
fn home_search(m: &mut Videos) {
    m.ytvideos.clear();
    build_home_search(m);
    let q = m.query.clone();
    ask(m, Job::YtSearch(q));
}

fn build_home_search(m: &mut Videos) {
    let mut b = vec![Block::Title(i18n::tf("plugin.videos.search.results", &[("q", &m.query)]))];
    let mine = library::list(&m.db, USER, &Filter { q: Some(m.query.clone()), limit: Some(24), ..Default::default() }).unwrap_or_default();
    if !mine.is_empty() {
        b.push(wide(t("plugin.videos.home.yourVideos").into(), items(mine)));
    }
    if !m.ytvideos.is_empty() {
        b.push(Block::Title("YouTube".into()));
        b.push(Block::Grid { cards: m.ytvideos.iter().map(yt_card).collect() });
    } else if !m.waiting.is_empty() {
        b.push(busy());
    } else if b.len() == 1 {
        b.push(status("ui/search", t("plugin.videos.discover.none"), t("plugin.videos.error.tryAgain")));
    }
    m.blocks = b;
}

// ---------- library ----------

fn library_view(m: &mut Videos) {
    let mut b = Vec::new();
    let empty_lib = || status("ui/video", t("plugin.videos.empty.library"), t("plugin.videos.empty.libraryBody"));
    match m.saved.lib {
        LibView::Overview => {
            let cont = lib(m, "continue", 16);
            if !cont.is_empty() {
                b.push(wide(t("plugin.videos.view.continue").into(), cont.into_iter().map(begun_card).collect()));
            }
            let shows = show_cards(m, None, false);
            if !shows.is_empty() {
                b.push(wide(t("plugin.videos.view.shows").into(), shows));
            }
            b.extend(added(m));
            let all = lib(m, "all", 600);
            if all.is_empty() {
                b.push(empty_lib());
            } else {
                b.push(Block::Title(t("plugin.videos.view.videos").into()));
                b.push(Block::Grid { cards: items(all) });
            }
        }
        LibView::Continue => {
            let v = lib(m, "continue", 200);
            b.push(if v.is_empty() { status("ui/history", t("plugin.videos.empty.continue"), t("plugin.videos.empty.continueBody")) } else { Block::Grid { cards: v.into_iter().map(begun_card).collect() } });
        }
        LibView::Shows => {
            let v = show_cards(m, None, false);
            b.push(if v.is_empty() { status("ui/layers", t("plugin.videos.empty.shows"), t("plugin.videos.empty.showsBody")) } else { Block::Grid { cards: v } });
        }
        LibView::Films => {
            let v = lib(m, "films", 600);
            b.push(if v.is_empty() { empty_lib() } else { Block::Grid { cards: items(v) } });
        }
        LibView::Folders => {
            let v = library::folder_view(&m.db, USER, &m.home, None).unwrap_or(Value::Null);
            let f = folders_of(&v);
            b.push(if f.is_empty() { empty_lib() } else { Block::Folders(f) });
        }
        LibView::Recent => {
            let v = lib(m, "recent", 200);
            b.push(if v.is_empty() { status("ui/rotate-left", t("plugin.videos.empty.recent"), "") } else { Block::Grid { cards: items(v) } });
        }
        LibView::Favorites => {
            let v = lib(m, "favorites", 600);
            b.push(if v.is_empty() { status("ui/star", t("plugin.videos.empty.favorites"), t("plugin.videos.empty.favoritesBody")) } else { Block::Grid { cards: items(v) } });
        }
        LibView::Lists => {}
    }
    m.blocks = b;
}

fn folders_of(v: &Value) -> Vec<(String, String, i64)> {
    v["folders"]
        .as_array()
        .map(|a| a.iter().map(|f| (f["path"].as_str().unwrap_or("").to_string(), f["name"].as_str().unwrap_or("").to_string(), f["videos"].as_i64().unwrap_or(-1))).collect())
        .unwrap_or_default()
}

fn library_search(m: &mut Videos) {
    let mut b = vec![Block::Title(i18n::tf("plugin.videos.search.results", &[("q", &m.query)]))];
    let shows = show_cards(m, Some(&m.query.clone()), false);
    if !shows.is_empty() {
        b.push(wide(t("plugin.videos.view.shows").into(), shows));
    }
    let v = library::list(&m.db, USER, &Filter { q: Some(m.query.clone()), limit: Some(300), ..Default::default() }).unwrap_or_default();
    if !v.is_empty() {
        b.push(Block::Grid { cards: items(v) });
    }
    if b.len() == 1 {
        b.push(status("ui/search", t("plugin.videos.search.none"), ""));
    }
    m.blocks = b;
}

fn detail(m: &mut Videos, d: &Detail) {
    match d {
        Detail::Show(name) => {
            let eps = library::list(&m.db, USER, &Filter { show: Some(name.clone()), limit: Some(5000), ..Default::default() }).unwrap_or_default();
            let watched = eps.iter().filter(|e| e.watched).count() as i64;
            let meta = [plural("plugin.videos.meta.episodes", eps.len() as i64), i18n::tf("plugin.videos.meta.watchedOf", &[("n", &watched.to_string()), ("total", &eps.len().to_string())])].join(" · ");
            let art = library::next_episode(&eps).map(item_art).unwrap_or_default();
            let mut b = vec![Block::Page { art, eyebrow: t("plugin.videos.view.shows").into(), title: name.clone(), meta, acts: vec![Act::Play] }];
            let mut season = None;
            let mut cards = Vec::new();
            for e in eps {
                if Some(e.season) != season {
                    if !cards.is_empty() {
                        b.push(Block::Grid { cards: std::mem::take(&mut cards) });
                    }
                    season = Some(e.season);
                    b.push(Block::Title(if e.season > 0 { i18n::tf("plugin.videos.meta.season", &[("n", &e.season.to_string())]) } else { t("plugin.videos.meta.specials").into() }));
                }
                cards.push(item_card(e));
            }
            if !cards.is_empty() {
                b.push(Block::Grid { cards });
            }
            m.blocks = b;
        }
        Detail::Folder(path) => {
            let v = library::folder_view(&m.db, USER, &m.home, Some(path)).unwrap_or(Value::Null);
            let vids: Vec<String> = v["videos"].as_array().map(|a| a.iter().filter_map(|x| x["id"].as_str().map(str::to_string)).collect()).unwrap_or_default();
            let list = library::by_ids(&m.db, USER, &vids).unwrap_or_default();
            let title = v["display"].as_str().unwrap_or(path).to_string();
            let art = list.first().map(item_art).unwrap_or_default();
            let mut b = vec![Block::Page { art, eyebrow: t("plugin.videos.view.folders").into(), title, meta: plural("plugin.videos.meta.videos", list.len() as i64), acts: if list.is_empty() { vec![] } else { vec![Act::PlayAll] } }];
            let f = folders_of(&v);
            if !f.is_empty() {
                b.push(Block::Folders(f));
            }
            if !list.is_empty() {
                b.push(Block::Grid { cards: items(list) });
            } else if b.len() == 1 {
                b.push(status("ui/folder", t("plugin.videos.empty.folder"), ""));
            }
            m.blocks = b;
        }
        Detail::List { id, name } => {
            let list = store::items(&m.db, USER, id).unwrap_or_default();
            let later = store::info(&m.db, USER, id).map(|(_, k)| k == "later").unwrap_or(false);
            let mut acts = Vec::new();
            if !list.is_empty() {
                acts.push(Act::PlayAll);
            }
            if !later {
                acts.extend([Act::RenameList, Act::DeleteList]);
            }
            let title = if later { t("plugin.videos.lists.later").to_string() } else { name.clone() };
            let art = list.first().map(item_art).unwrap_or_default();
            let mut b = vec![Block::Page { art, eyebrow: t("plugin.videos.section.lists").into(), title, meta: plural("plugin.videos.meta.videos", list.len() as i64), acts }];
            if list.is_empty() {
                b.push(if later { status("ui/history", t("plugin.videos.empty.later"), t("plugin.videos.empty.laterBody")) } else { status("ui/list-ordered", t("plugin.videos.empty.list"), t("plugin.videos.empty.listBody")) });
            } else {
                b.push(Block::Grid { cards: items(list) });
            }
            m.blocks = b;
        }
        Detail::Video(id) => {
            let Ok(Some(it)) = library::item(&m.db, USER, id) else {
                m.blocks = vec![status("ui/video", t("plugin.videos.toast.openFailed"), "")];
                return;
            };
            let mut acts = vec![Act::Play];
            if it.resume_ms() > 0 {
                acts.push(Act::PlayFromStart);
            }
            acts.extend([Act::Later, if it.favorite { Act::Unfavorite } else { Act::Favorite }, if it.watched { Act::Unwatched } else { Act::Watched }]);
            if !it.page_url.is_empty() {
                acts.push(Act::SourcePage);
            }
            let source = Source::parse(&it.source).map(|s| s.name().to_string()).unwrap_or_default();
            let length = if it.duration_ms > 0 { clock(it.duration_ms as f64 / 1000.0) } else { String::new() };
            let size = if it.height > 0 { format!("{}p", it.height) } else { String::new() };
            let year = if it.year > 0 { it.year.to_string() } else { String::new() };
            let meta = [it.author.clone(), year, length, size].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            let eyebrow = left(&it).unwrap_or(source);
            let mut b = vec![Block::Page { art: item_art(&it), eyebrow, title: video_title(&it), meta, acts }];
            // What stands beside it on the disk.
            let near = |i: &Item| i.id != it.id && !i.is_stream() && i.folder == it.folder;
            if !it.is_stream() && !it.folder.is_empty() {
                let others: Vec<Item> = lib(m, "all", 600).into_iter().filter(near).collect();
                if !others.is_empty() {
                    b.push(wide(t("plugin.videos.view.videos").into(), items(others)));
                }
            }
            m.blocks = b;
        }
        Detail::Topic(name) => {
            m.ytvideos.clear();
            m.blocks = vec![Block::Page { art: String::new(), eyebrow: "YouTube".into(), title: name.clone(), meta: String::new(), acts: vec![] }, busy()];
            ask(m, Job::YtTopic(name.clone()));
        }
    }
}

// ---------- discover ----------

pub fn source(m: &Videos) -> Source {
    Source::parse(&m.saved.discover.source).unwrap_or(Source::Archive)
}

pub fn view_label(v: &str) -> String {
    let s = i18n::tn("plugin.videos.discover.view", v);
    if s.is_empty() {
        let mut c = v.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    } else {
        s.to_string()
    }
}

fn discover_chips(m: &Videos) -> Block {
    let src = source(m);
    // Its views (films, cartoons...) are tags: they are in the tags menu.
    Block::Chips(vec![Chip { menu: true, ..Chip::new(src.name(), false, ChipAct::Source) }])
}

fn discover_page(m: &mut Videos, offset: usize) {
    m.disc_offset = offset;
    m.dvideos.clear();
    build_discover(m, true);
    let q = Query { view: m.saved.discover.view.clone(), query: m.query.clone(), limit: DISCOVER_PAGE, offset };
    let s = source(m);
    ask(m, Job::Discover(s, q));
}

pub fn load_more(m: &mut Videos) {
    m.blocks.retain(|b| !matches!(b, Block::More));
    m.blocks.push(busy());
    m.disc_offset += DISCOVER_PAGE;
    let q = Query { view: m.saved.discover.view.clone(), query: m.query.clone(), limit: DISCOVER_PAGE, offset: m.disc_offset };
    let s = source(m);
    ask(m, Job::Discover(s, q));
}

fn build_discover(m: &mut Videos, waiting: bool) {
    let mut b = vec![discover_chips(m)];
    if !m.query.is_empty() {
        b.push(Block::Title(i18n::tf("plugin.videos.search.results", &[("q", &m.query)])));
    }
    if !m.dvideos.is_empty() {
        b.push(Block::Grid { cards: m.dvideos.iter().map(dvideo_card).collect() });
    }
    let name = source(m).name();
    if waiting {
        b.push(busy());
    } else if m.dvideos.is_empty() {
        b.push(status("ui/search", t("plugin.videos.discover.none"), i18n::tf("plugin.videos.discover.noneQuery", &[("source", name)])));
    } else if m.dvideos.len() >= m.disc_offset + DISCOVER_PAGE.min(20) {
        b.push(Block::More);
    }
    m.blocks = b;
}

// ---------- lists ----------

fn lists(m: &mut Videos) {
    let v = store::lists(&m.db, USER).unwrap_or(Value::Null);
    let q = m.query.to_lowercase();
    let mut cards: Vec<Card> = v
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|l| q.is_empty() || l["name"].as_str().unwrap_or("").to_lowercase().contains(&q))
                .map(|l| {
                    let later = l["kind"] == "later";
                    let name = l["name"].as_str().unwrap_or("").to_string();
                    Card {
                        title: if later { t("plugin.videos.lists.later").to_string() } else { name.clone() },
                        sub: plural("plugin.videos.meta.videos", l["videos"].as_i64().unwrap_or(0)),
                        art: thumb_art(&m.db, l["thumb_url"].as_str().unwrap_or("")),
                        progress: 0.0,
                        badge: String::new(),
                        data: Payload::List { id: l["id"].as_str().unwrap_or("").to_string(), name, later },
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    cards.push(Card { title: t("plugin.videos.lists.new").into(), sub: String::new(), art: String::new(), progress: 0.0, badge: String::new(), data: Payload::NewList });
    m.blocks = vec![Block::Grid { cards }];
}

// ---------- answers ----------

/// A network answer for the page shown.
pub fn answer(m: &mut Videos, d: Done) {
    let home = m.saved.section == Section::Home && m.trail.is_empty();
    match d {
        Done::Discover(src, r) => {
            if home && m.query.is_empty() {
                if let Ok(Page { videos, .. }) = r {
                    if !videos.is_empty() {
                        m.home_disc.push((src.key().to_string(), videos));
                    }
                }
                build_home(m);
            } else if m.saved.section == Section::Discover {
                let failed = r.is_err();
                if let Ok(p) = r {
                    m.dvideos.extend(p.videos);
                }
                if failed && m.dvideos.is_empty() {
                    let name = source(m).name();
                    m.blocks = vec![discover_chips(m), status("ui/warning", i18n::tf("plugin.videos.discover.offline", &[("source", name)]), t("plugin.videos.error.tryAgain"))];
                } else {
                    build_discover(m, false);
                }
            }
        }
        Done::YtHome { chips, shelves } => {
            if home && m.query.is_empty() {
                m.yt_chips = chips;
                m.yt_shelves = shelves;
                build_home(m);
            }
        }
        Done::YtSearch(q, r) => {
            if home && q == m.query {
                m.ytvideos = r.unwrap_or_default();
                build_home_search(m);
            }
        }
        Done::YtTopic(name, r) => {
            if m.trail.last() == Some(&Detail::Topic(name.clone())) {
                let list = r.unwrap_or_default();
                m.blocks.retain(|b| matches!(b, Block::Page { .. }));
                if list.is_empty() {
                    m.blocks.push(status("ui/search", t("plugin.videos.discover.none"), t("plugin.videos.error.tryAgain")));
                } else {
                    m.blocks.push(Block::Grid { cards: list.iter().map(yt_card).collect() });
                }
                m.ytvideos = list;
            }
        }
        _ => {}
    }
}

/// The cards of block `b`, if it has any.
pub fn block_cards(m: &Videos, b: usize) -> Option<&[Card]> {
    cards_of(&m.blocks, b)
}

/// The cards of block `b`, when it has any.
pub fn cards_of(blocks: &[Block], b: usize) -> Option<&[Card]> {
    match blocks.get(b) {
        Some(Block::Shelf { cards, .. } | Block::Grid { cards } | Block::Hero { cards, .. }) => Some(cards),
        _ => None,
    }
}

/// Every video of the page shown, in order (Play all).
pub fn page_items(m: &Videos) -> Vec<Item> {
    m.blocks
        .iter()
        .flat_map(|b| match b {
            Block::Grid { cards } => cards.iter().filter_map(|c| c.item().cloned()).collect::<Vec<_>>(),
            _ => Vec::new(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(path: &str) -> Item {
        let db = lite_compat::Db::open(":memory:").unwrap();
        db.migrate(lite_videos_core::MIGRATIONS).unwrap();
        let _ = path;
        // No row: build one by hand through a discover store round trip.
        let d = DVideo { id: "archive:x".into(), source: "archive".into(), source_id: "x".into(), title: "A film".into(), duration_s: 125, stream_url: "https://example.org/x.mp4".into(), artwork: "https://example.org/x.jpg".into(), ..Default::default() };
        let id = discover::store(&db, USER, &d).unwrap();
        library::item(&db, USER, &id).unwrap().unwrap()
    }

    #[test]
    fn a_stream_card_shows_its_artwork_and_length() {
        let c = item_card(it(""));
        assert_eq!(c.title, "A film");
        assert_eq!(c.art, "https://example.org/x.jpg");
        assert_eq!(c.badge, "2:05");
        assert!(c.playable());
    }

    #[test]
    fn youtube_cards_take_the_wide_still() {
        let v = VideoResult { video_id: "dQw4w9WgXcQ".into(), title: "T".into(), channel: "C".into(), duration: "3:33".into(), thumbnail: None };
        let c = yt_card(&v);
        assert_eq!(c.art, "https://i.ytimg.com/vi/dQw4w9WgXcQ/mqdefault.jpg");
        assert_eq!(c.badge, "3:33");
    }

    #[test]
    fn view_labels_fall_back_to_the_key() {
        assert_eq!(view_label("gaming"), "Gaming");
    }
}
