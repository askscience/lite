//! Discover: find and download legally free e-books.
//!
//! Sources:
//! - **Project Gutenberg**, through Gutendex (JSON) with Gutenberg's own OPDS
//!   search as the fallback ([`gutenberg`]).
//! - **Standard Ebooks**: only the public "new releases" Atom feed; their
//!   full OPDS catalogue and search need a Patron account (HTTP 401), which
//!   the user can add as a catalogue of their own.
//! - **OPDS catalogues** the user adds by URL (a Calibre server, a library),
//!   with navigation, acquisition, OpenSearch and HTTP basic auth.
//!
//! Every fetch runs here, in the plugin process, with timeouts and size
//! limits ([`net`]). Searches are cached for ten minutes. Results carry ids
//! (`gutenberg:<n>`, `standard:<path>`, `cat:<catalog>:<hash>`) that
//! [`download`] accepts; the books downloaded are recorded per source so a
//! result can say it is already in the library.
//!
//! Language: lists follow the language the caller asks for (the desktop
//! language in the window, the conversation's language for the assistant).
//! When a source has no books in it, English is shown and `lang_missing` is
//! set; when it has only a few, English books follow them.

pub mod arxiv;
pub mod arxiv_html;
pub mod crypto;
pub mod gutenberg;
pub mod net;
pub mod opds;
pub mod store;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value as Json};
use lite_compat::db::Db;
use lite_compat::errors::AppError;

use crate::store::BookRow;
use crate::{library, paths};
use net::Access;
use store::Catalog;

pub const STANDARD_NEW: &str = "https://standardebooks.org/feeds/atom/new-releases";
const CACHE_TTL: Duration = Duration::from_secs(600);
const CACHE_MAX: usize = 64;
/// Fewer books than this in the asked language: English ones follow.
const FEW: usize = 8;
const GUTENDEX_TIMEOUT: Duration = Duration::from_secs(12);
const FEED_TIMEOUT: Duration = Duration::from_secs(25);

/// One book a source offers.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Item {
    pub id: String,
    /// `gutenberg`, `standard` or `catalog`.
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
    pub title: String,
    pub authors: Vec<String>,
    pub language: String,
    pub summary: String,
    pub subjects: Vec<String>,
    pub published: String,
    /// Remote cover address (the window gets the proxied `cover_url`).
    #[serde(skip)]
    pub cover: Option<String>,
    /// The download address.
    #[serde(skip)]
    pub download: Option<String>,
    /// A per-book feed to read the download from (OPDS catalogues that only
    /// link to one).
    #[serde(skip)]
    pub subsection: Option<String>,
    pub mime: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloads: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The id the source knows the book by (recorded with the download).
    #[serde(skip)]
    pub source_id: String,
    /// arXiv papers: version, categories, links, BibTeX.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arxiv: Option<arxiv::ArxivInfo>,
}

impl Item {
    /// The `reader_downloads.source` of this item.
    pub fn source_key(&self) -> String {
        match &self.catalog_id {
            Some(c) => format!("catalog:{c}"),
            None => self.source.clone(),
        }
    }

    pub fn source_ref(&self) -> String {
        if !self.source_id.is_empty() {
            return self.source_id.clone();
        }
        self.id.split_once(':').map(|(_, r)| r.to_string()).unwrap_or_default()
    }
}

/// What the caller asks for.
#[derive(Debug, Clone, Default)]
pub struct Query {
    /// `gutenberg` (default), `standard` or `catalog`.
    pub source: String,
    pub catalog: Option<String>,
    /// A ready-made list (`popular`, `poetry`, …).
    pub list: Option<String>,
    pub query: String,
    /// Two-letter language; empty for every language.
    pub lang: String,
    pub page: u32,
    /// A catalogue page to open (navigation or "next").
    pub url: Option<String>,
    /// arXiv: an author to search, the field the words are searched in
    /// (`all`, `ti`, `abs`, `au`), a category or archive, the order
    /// (`latest`, `relevance`) and the page size.
    pub author: String,
    pub field: String,
    pub category: Option<String>,
    pub sort: String,
    pub limit: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Results {
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
    pub title: String,
    pub items: Vec<Item>,
    pub navigation: Vec<opds::NavLink>,
    pub lists: Vec<&'static str>,
    pub list: String,
    pub lang: String,
    /// The source has no books in `lang`: these are English.
    pub lang_missing: bool,
    /// English books were added after the few in `lang`.
    pub english_added: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_url: Option<String>,
    pub searchable: bool,
    /// Which service answered (`gutendex`, `gutenberg-opds`, `standard-feed`, `opds`).
    pub via: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// arXiv: the category listed, the order, the number of matches and
    /// the categories the user follows.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub category: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sort: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub follows: Vec<String>,
}

/* ── Cache and the result registry ────────────────────────── */

type CacheEntry = (Instant, Vec<u8>, String);

fn cache() -> &'static Mutex<HashMap<String, CacheEntry>> {
    static C: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_get(key: &str) -> Option<(Vec<u8>, String)> {
    let c = cache().lock().unwrap_or_else(|e| e.into_inner());
    c.get(key).filter(|(t, _, _)| t.elapsed() < CACHE_TTL).map(|(_, b, u)| (b.clone(), u.clone()))
}

fn cache_put(key: &str, body: &[u8], final_url: &str) {
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    c.retain(|_, (t, _, _)| t.elapsed() < CACHE_TTL);
    if c.len() >= CACHE_MAX {
        if let Some(oldest) = c.iter().min_by_key(|(_, (t, _, _))| *t).map(|(k, _)| k.clone()) {
            c.remove(&oldest);
        }
    }
    c.insert(key.to_string(), (Instant::now(), body.to_vec(), final_url.to_string()));
}

fn registry() -> &'static Mutex<HashMap<String, Item>> {
    static R: OnceLock<Mutex<HashMap<String, Item>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

fn remember(items: &[Item]) {
    let mut r = registry().lock().unwrap_or_else(|e| e.into_inner());
    if r.len() > 4000 {
        r.clear();
    }
    for i in items {
        r.insert(i.id.clone(), i.clone());
    }
}

pub fn remembered(id: &str) -> Option<Item> {
    registry().lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
}

/// Fetch through the cache.
async fn fetch_cached(url: &url::Url, access: &Access, accept: &str, timeout: Duration, scope: &str) -> Result<(Vec<u8>, url::Url), String> {
    let key = format!("{scope}|{url}");
    if let Some((body, final_url)) = cache_get(&key) {
        return Ok((body, url::Url::parse(&final_url).unwrap_or_else(|_| url.clone())));
    }
    let (body, final_url, _ct) = net::fetch_text(url, access, accept, timeout).await?;
    cache_put(&key, &body, final_url.as_str());
    Ok((body, final_url))
}

fn bad(e: String) -> AppError {
    AppError::BadRequest(e)
}

/// Two-letter language code from `it`, `it-IT`, `it_IT.UTF-8`.
pub fn lang_code(raw: &str) -> String {
    let base: String = raw.trim().chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
    if base.len() == 2 || base.len() == 3 { base } else { String::new() }
}

/// Stable sort: `lang` first, then English, then the rest.
pub fn language_first(items: &mut [Item], lang: &str) {
    let rank = |i: &Item| {
        let l = i.language.to_ascii_lowercase();
        if !lang.is_empty() && l.starts_with(lang) {
            0
        } else if l.starts_with("en") {
            1
        } else if l.is_empty() {
            2
        } else {
            3
        }
    };
    items.sort_by_key(rank);
}

/* ── Browsing ─────────────────────────────────────────────── */

/// Browse or search a source.
pub async fn browse(db: &Db, uid: &str, q: &Query) -> Result<Results, AppError> {
    let mut res = match q.source.as_str() {
        "standard" | "standard_ebooks" | "standardebooks" => browse_standard(q).await?,
        "arxiv" => arxiv::browse(db, uid, q).await?,
        "catalog" | "opds" => {
            let key = q.catalog.as_deref().ok_or_else(|| AppError::BadRequest("which catalogue? (catalog)".into()))?;
            let cat = store::resolve(db, uid, key)?;
            browse_catalog(db, uid, &cat, q).await?
        }
        _ => browse_gutenberg(q).await?,
    };
    res.lang = q.lang.clone();
    remember(&res.items);
    Ok(res)
}

async fn gutenberg_page(query: &str, lang: &str, topic: &str, page: u32) -> Result<(Vec<Item>, u64, bool, &'static str), String> {
    let g = url::Url::parse(&gutenberg::gutendex_url(query, lang, topic, page)).map_err(|e| e.to_string())?;
    let first = match fetch_cached(&g, &Access::default(), "application/json", GUTENDEX_TIMEOUT, "gutendex").await {
        Ok((body, _)) => gutenberg::parse_gutendex(&body),
        Err(e) => Err(e),
    };
    match first {
        Ok((items, count, more)) => Ok((items, count, more, "gutendex")),
        Err(gutendex_err) => {
            let u = url::Url::parse(&gutenberg::pg_opds_url(query, lang, topic, page)).map_err(|e| e.to_string())?;
            match fetch_cached(&u, &Access::default(), "application/atom+xml", FEED_TIMEOUT, "pg").await {
                Ok((body, final_url)) => {
                    let feed = opds::parse_feed(&String::from_utf8_lossy(&body), &final_url)?;
                    let items = gutenberg::items_from_pg_feed(&feed, lang);
                    let n = items.len() as u64;
                    Ok((items, n, feed.next.is_some(), "gutenberg-opds"))
                }
                Err(pg_err) => Err(format!("Project Gutenberg cannot be reached right now ({gutendex_err}; {pg_err})")),
            }
        }
    }
}

async fn browse_gutenberg(q: &Query) -> Result<Results, AppError> {
    let list = q.list.clone().filter(|l| gutenberg::topic_of(l).is_some()).unwrap_or_else(|| "popular".into());
    let topic = if q.query.trim().is_empty() { gutenberg::topic_of(&list).unwrap_or("") } else { "" };
    let page = q.page.max(1);
    let mut res = Results {
        source: "gutenberg".into(),
        title: "Project Gutenberg".into(),
        lists: gutenberg::LISTS.iter().map(|(id, _)| *id).collect(),
        list: if q.query.trim().is_empty() { list.clone() } else { String::new() },
        searchable: true,
        ..Default::default()
    };
    let lang = q.lang.as_str();
    if !q.query.trim().is_empty() {
        // A search spans every language; the asked one comes first.
        let (mut items, _count, more, via) = gutenberg_page(&q.query, "", "", page).await.map_err(bad)?;
        language_first(&mut items, lang);
        res.items = items;
        res.next_page = more.then_some(page + 1);
        res.via = via.into();
        return Ok(res);
    }
    let (items, count, more, via) = gutenberg_page("", lang, topic, page).await.map_err(bad)?;
    res.via = via.into();
    res.items = items;
    res.next_page = more.then_some(page + 1);
    if !lang.is_empty() && lang != "en" && page == 1 {
        if count == 0 {
            let (en, _, more_en, _) = gutenberg_page("", "en", topic, 1).await.map_err(bad)?;
            res.items = en;
            res.lang_missing = true;
            res.next_page = more_en.then_some(2);
        } else if (count as usize) < FEW && !more {
            if let Ok((en, _, _, _)) = gutenberg_page("", "en", topic, 1).await {
                res.items.extend(en.into_iter().take(24));
                res.english_added = true;
            }
        }
    }
    Ok(res)
}

async fn browse_standard(q: &Query) -> Result<Results, AppError> {
    let u = url::Url::parse(STANDARD_NEW).map_err(|e| AppError::Internal(e.to_string()))?;
    let (body, final_url) = fetch_cached(&u, &Access::default(), "application/atom+xml", FEED_TIMEOUT, "standard").await.map_err(bad)?;
    let feed = opds::parse_feed(&String::from_utf8_lossy(&body), &final_url).map_err(bad)?;
    let mut items: Vec<Item> = feed
        .books
        .iter()
        .filter_map(|e| {
            let slug = e.id.strip_prefix("https://standardebooks.org/ebooks/")?.trim_matches('/').to_string();
            Some(Item {
                id: format!("standard:{slug}"),
                source: "standard".into(),
                title: e.title.clone(),
                authors: e.authors.clone(),
                language: "en".into(),
                summary: e.summary.clone(),
                subjects: e.subjects.iter().filter(|s| s.as_str() != "Fiction" || e.subjects.len() == 1).cloned().collect(),
                published: e.published.clone(),
                cover: e.thumbnail.clone().or(e.cover.clone()),
                download: e.acquisition.as_ref().map(|a| a.url.clone()).or_else(|| Some(standard_epub_url(&slug))),
                mime: "application/epub+zip".into(),
                page: e.page.clone(),
                size: e.acquisition.as_ref().and_then(|a| a.length),
                source_id: slug,
                ..Default::default()
            })
        })
        .collect();
    let words: Vec<String> = q.query.to_lowercase().split_whitespace().map(str::to_string).collect();
    if !words.is_empty() {
        items.retain(|i| {
            let hay = format!("{} {}", i.title, i.authors.join(" ")).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        });
    }
    let lang = q.lang.as_str();
    Ok(Results {
        source: "standard".into(),
        title: "Standard Ebooks".into(),
        items,
        lists: vec!["new"],
        list: "new".into(),
        lang_missing: !lang.is_empty() && lang != "en",
        searchable: false,
        via: "standard-feed".into(),
        note: Some("Only Standard Ebooks' newest releases are public; their full catalogue needs a Patron account (add it as a catalogue with your credentials).".into()),
        ..Default::default()
    })
}

/// The EPUB of a Standard Ebooks book from its path (`author/title[/translator]`).
pub fn standard_epub_url(slug: &str) -> String {
    format!("https://standardebooks.org/ebooks/{slug}/downloads/{}.epub", slug.replace('/', "_"))
}

/// How to reach a catalogue: LAN client and credentials for its own origin.
pub async fn catalog_access(cat: &Catalog) -> Result<(url::Url, Access), AppError> {
    let root = net::check_url(&cat.url).map_err(bad)?;
    let lan = net::resolves_private(&root).await;
    Ok((root, Access { lan, auth: cat.auth() }))
}

/// The access for a URL met in a catalogue: credentials only on the
/// catalogue's origin; another origin is fetched as a public address.
pub fn access_for(root: &url::Url, base: &Access, target: &url::Url) -> Result<Access, AppError> {
    if net::same_origin(root, target) {
        Ok(base.clone())
    } else if net::is_private_host(target) {
        Err(AppError::BadRequest("the catalogue links to a private address on another host".into()))
    } else {
        Ok(Access::default())
    }
}

fn short_hash(s: &str) -> String {
    // FNV-1a, 64 bit: stable across runs, enough to tell entries apart.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

pub fn item_from_entry(cat_id: &str, e: &opds::Entry) -> Item {
    let key = if e.id.is_empty() { e.acquisition.as_ref().map(|a| a.url.clone()).unwrap_or_else(|| e.title.clone()) } else { e.id.clone() };
    Item {
        id: format!("cat:{cat_id}:{}", short_hash(&key)),
        source: "catalog".into(),
        catalog_id: Some(cat_id.to_string()),
        title: e.title.clone(),
        authors: e.authors.clone(),
        language: e.language.clone(),
        summary: e.summary.clone(),
        subjects: e.subjects.clone(),
        published: e.published.clone(),
        cover: e.thumbnail.clone().or(e.cover.clone()),
        download: e.acquisition.as_ref().map(|a| a.url.clone()),
        subsection: e.subsection.clone(),
        mime: e.acquisition.as_ref().map(|a| a.mime.clone()).unwrap_or_else(|| "application/epub+zip".into()),
        page: e.page.clone(),
        size: e.acquisition.as_ref().and_then(|a| a.length),
        source_id: key,
        ..Default::default()
    }
}

async fn search_template(db: &Db, uid: &str, cat: &Catalog, root: &url::Url, access: &Access, feed: Option<&opds::Feed>) -> Result<Option<String>, AppError> {
    if !cat.search_template.is_empty() {
        return Ok(Some(cat.search_template.clone()));
    }
    let Some(link) = feed.and_then(|f| f.search.clone()) else { return Ok(None) };
    let template = match link {
        opds::SearchLink::Template(t) => t,
        opds::SearchLink::Description(d) => {
            let du = net::check_url(&d).map_err(bad)?;
            let acc = access_for(root, access, &du)?;
            let (body, final_url, _) = net::fetch_text(&du, &acc, "application/opensearchdescription+xml,application/xml", FEED_TIMEOUT).await.map_err(bad)?;
            match opds::parse_opensearch(&String::from_utf8_lossy(&body), &final_url) {
                Ok(t) => t,
                Err(_) => return Ok(None),
            }
        }
    };
    store::set_search_template(db, uid, &cat.id, &template)?;
    Ok(Some(template))
}

async fn fetch_feed(root: &url::Url, access: &Access, target: &url::Url, cat_id: &str) -> Result<opds::Feed, AppError> {
    let acc = access_for(root, access, target)?;
    let (body, final_url) = fetch_cached(target, &acc, "application/atom+xml;profile=opds-catalog,application/atom+xml;q=0.9,*/*;q=0.5", FEED_TIMEOUT, &format!("cat:{cat_id}")).await.map_err(bad)?;
    opds::parse_feed(&String::from_utf8_lossy(&body), &final_url).map_err(bad)
}

async fn browse_catalog(db: &Db, uid: &str, cat: &Catalog, q: &Query) -> Result<Results, AppError> {
    let (root, access) = catalog_access(cat).await?;
    let mut res = Results {
        source: "catalog".into(),
        catalog_id: Some(cat.id.clone()),
        title: cat.title.clone(),
        via: "opds".into(),
        start_url: Some(root.to_string()),
        ..Default::default()
    };
    let feed = if !q.query.trim().is_empty() {
        let start = if cat.search_template.is_empty() { Some(fetch_feed(&root, &access, &root, &cat.id).await?) } else { None };
        let template = search_template(db, uid, cat, &root, &access, start.as_ref())
            .await?
            .ok_or_else(|| AppError::BadRequest(format!("\"{}\" has no search", cat.title)))?;
        let u = net::check_url(&opds::fill_template(&template, q.query.trim(), q.page.max(1), 25)).map_err(bad)?;
        res.searchable = true;
        fetch_feed(&root, &access, &u, &cat.id).await?
    } else {
        let target = match q.url.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(u) => net::check_url(u).map_err(bad)?,
            None => root.clone(),
        };
        let f = fetch_feed(&root, &access, &target, &cat.id).await?;
        res.searchable = !cat.search_template.is_empty() || f.search.is_some();
        f
    };
    if !feed.title.is_empty() && q.url.is_some() {
        res.title = feed.title.clone();
    }
    res.items = feed.books.iter().map(|e| item_from_entry(&cat.id, e)).collect();
    language_first(&mut res.items, &q.lang);
    res.navigation = feed.navigation.clone();
    res.next_url = feed.next.clone();
    Ok(res)
}

/// Add a catalogue: the address must answer with an OPDS / Atom feed
/// (with the credentials, when given).
pub async fn add_catalog(db: &Db, uid: &str, raw_url: &str, title: &str, username: &str, password: &str) -> Result<Catalog, AppError> {
    let u = net::check_url(raw_url).map_err(bad)?;
    let probe = Catalog {
        id: "new".into(),
        title: String::new(),
        url: u.to_string(),
        username: username.trim().to_string(),
        password: password.to_string(),
        has_password: !password.is_empty(),
        search_template: String::new(),
    };
    let (root, access) = catalog_access(&probe).await?;
    let (body, final_url, _) = net::fetch_text(&root, &access, "application/atom+xml;profile=opds-catalog,application/atom+xml;q=0.9,*/*;q=0.5", FEED_TIMEOUT).await.map_err(bad)?;
    let feed = opds::parse_feed(&String::from_utf8_lossy(&body), &final_url).map_err(|_| AppError::BadRequest("this address is not an OPDS catalogue".into()))?;
    let name = if !title.trim().is_empty() {
        title.trim().to_string()
    } else if !feed.title.is_empty() {
        feed.title.clone()
    } else {
        root.host_str().unwrap_or("Catalogue").to_string()
    };
    let cat = store::insert(db, uid, &name, root.as_str(), username.trim(), password, "")?;
    // Learn the search template now (best effort).
    let _ = search_template(db, uid, &cat, &root, &access, Some(&feed)).await;
    Ok(store::get(db, uid, &cat.id)?.unwrap_or(cat))
}

/* ── Covers ───────────────────────────────────────────────── */

/// The window's address for a cover (proxied through the plugin).
pub fn cover_route(item: &Item) -> Option<String> {
    let c = item.cover.as_ref()?;
    let mut s = format!("/api/reader/discover/cover?u={}", pct(c));
    if let Some(cat) = &item.catalog_id {
        s.push_str(&format!("&c={}", pct(cat)));
    }
    Some(s)
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Fetch a cover for the proxy: built-in hosts without a catalogue; with
/// one, its own origin (with its credentials) or a public host.
pub async fn cover(db: &Db, uid: &str, raw: &str, catalog: Option<&str>) -> Result<(Vec<u8>, String), AppError> {
    let u = net::check_url(raw).map_err(bad)?;
    let access = match catalog.filter(|c| !c.is_empty()) {
        None => {
            if !net::is_builtin_host(&u) {
                return Err(AppError::BadRequest("covers are only fetched from the known sources".into()));
            }
            Access::default()
        }
        Some(cid) => {
            let cat = store::get(db, uid, cid)?.ok_or_else(|| AppError::NotFound("catalogue not found".into()))?;
            let (root, base) = catalog_access(&cat).await?;
            access_for(&root, &base, &u)?
        }
    };
    net::fetch_image(&u, &access).await.map_err(bad)
}

/* ── JSON for the window and the tools ────────────────────── */

/// Item JSON for the window: proxied cover and the library copy, if any.
pub fn item_json(item: &Item, in_library: Option<&String>) -> Json {
    let mut v = serde_json::to_value(item).unwrap_or(Json::Null);
    v["cover_url"] = cover_route(item).map(Json::String).unwrap_or(Json::Null);
    v["in_library"] = in_library.map(|b| Json::String(b.clone())).unwrap_or(Json::Null);
    v["downloadable"] = json!(item.download.is_some() || item.subsection.is_some());
    v
}

pub fn results_json(db: &Db, uid: &str, r: &Results) -> Result<Json, AppError> {
    let have = store::downloaded_map(db, uid)?;
    let mut v = serde_json::to_value(r).unwrap_or(Json::Null);
    v["items"] = Json::Array(r.items.iter().map(|i| item_json(i, have.get(&(i.source_key(), i.source_ref())))).collect());
    Ok(v)
}

/* ── Downloads ────────────────────────────────────────────── */

/// A download the caller named, resolved to an address and a source.
#[derive(Debug, Clone)]
pub struct Target {
    pub item: Item,
    pub url: url::Url,
    pub access: Access,
}

impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Access").field("lan", &self.lan).field("auth", &self.auth.as_ref().map(|_| "…")).finish()
    }
}

fn gutenberg_number_in(u: &url::Url) -> Option<u64> {
    if let Some(n) = opds::gutenberg_number(u.as_str()) {
        return Some(n);
    }
    // `/cache/epub/<n>/pg<n>-images-3.epub`, `/files/<n>/…`
    let segs: Vec<&str> = u.path_segments()?.collect();
    match segs.as_slice() {
        ["cache", "epub", n, ..] | ["files", n, ..] => n.parse().ok(),
        _ => None,
    }
}

/// Resolve an item id or a URL to what to download.
pub async fn resolve_target(db: &Db, uid: &str, id: Option<&str>, raw_url: Option<&str>) -> Result<Target, AppError> {
    if let Some(id) = id.map(str::trim).filter(|s| !s.is_empty()) {
        let known = remembered(id);
        if let Some(n) = id.strip_prefix("gutenberg:") {
            let n: u64 = n.trim().parse().map_err(|_| AppError::BadRequest(format!("not a Gutenberg id: {id}")))?;
            let item = known.unwrap_or_else(|| Item {
                id: id.to_string(),
                source: "gutenberg".into(),
                download: Some(gutenberg::epub_url(n)),
                mime: "application/epub+zip".into(),
                ..Default::default()
            });
            let u = net::check_url(item.download.as_deref().unwrap_or(&gutenberg::epub_url(n))).map_err(bad)?;
            return Ok(Target { item, url: u, access: Access::default() });
        }
        if let Some(slug) = id.strip_prefix("standard:") {
            let slug = slug.trim().trim_matches('/');
            if slug.is_empty() || slug.contains("..") || slug.contains('?') || slug.contains('#') {
                return Err(AppError::BadRequest(format!("not a Standard Ebooks id: {id}")));
            }
            let item = known.unwrap_or_else(|| Item {
                id: id.to_string(),
                source: "standard".into(),
                download: Some(standard_epub_url(slug)),
                mime: "application/epub+zip".into(),
                source_id: slug.to_string(),
                ..Default::default()
            });
            let u = net::check_url(item.download.as_deref().unwrap_or(&standard_epub_url(slug))).map_err(bad)?;
            if !net::is_builtin_host(&u) {
                return Err(AppError::BadRequest("not a Standard Ebooks address".into()));
            }
            return Ok(Target { item, url: u, access: Access::default() });
        }
        if id.starts_with("cat:") {
            let mut item = known.ok_or_else(|| AppError::NotFound("this result is no longer known: search the catalogue again".into()))?;
            let cid = item.catalog_id.clone().unwrap_or_default();
            let cat = store::get(db, uid, &cid)?.ok_or_else(|| AppError::NotFound("catalogue not found".into()))?;
            let (root, base) = catalog_access(&cat).await?;
            if item.download.is_none() {
                // Only a per-book feed: read the download from it.
                let sub = item.subsection.clone().ok_or_else(|| AppError::BadRequest(format!("\"{}\" has no free download", item.title)))?;
                let su = net::check_url(&sub).map_err(bad)?;
                let feed = fetch_feed(&root, &base, &su, &cid).await?;
                let acq = feed
                    .books
                    .iter()
                    .find_map(|e| e.acquisition.clone())
                    .ok_or_else(|| AppError::BadRequest(format!("\"{}\" has no free download", item.title)))?;
                item.mime = acq.mime.clone();
                item.download = Some(acq.url);
            }
            let u = net::check_url(item.download.as_deref().unwrap_or_default()).map_err(bad)?;
            let access = access_for(&root, &base, &u)?;
            return Ok(Target { item, url: u, access });
        }
        return Err(AppError::BadRequest(format!("unknown result id: {id} (use an id from reader_discover)")));
    }
    let raw = raw_url.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| AppError::BadRequest("give a result id or a download address".into()))?;
    let u = net::check_url(raw).map_err(bad)?;
    if net::is_builtin_host(&u) {
        let host = u.host_str().unwrap_or("").to_ascii_lowercase();
        if host.contains("gutenberg.org") {
            let n = gutenberg_number_in(&u).ok_or_else(|| AppError::BadRequest("not a Project Gutenberg book address".into()))?;
            // A book page or any format link: the EPUB is downloaded.
            let epub = if u.path().ends_with(".epub") || u.path().contains(".epub") { u.to_string() } else { gutenberg::epub_url(n) };
            let item = remembered(&format!("gutenberg:{n}")).unwrap_or(Item {
                id: format!("gutenberg:{n}"),
                source: "gutenberg".into(),
                mime: "application/epub+zip".into(),
                ..Default::default()
            });
            return Ok(Target { item, url: net::check_url(&epub).map_err(bad)?, access: Access::default() });
        }
        if host == "standardebooks.org" {
            let path = u.path().trim_start_matches("/ebooks/").to_string();
            let slug = path.split("/downloads").next().unwrap_or("").trim_matches('/').to_string();
            if slug.is_empty() || u.path() == path {
                return Err(AppError::BadRequest("not a Standard Ebooks book address".into()));
            }
            let epub = if u.path().ends_with(".epub") { u.to_string() } else { standard_epub_url(&slug) };
            let item = remembered(&format!("standard:{slug}")).unwrap_or(Item {
                id: format!("standard:{slug}"),
                source: "standard".into(),
                mime: "application/epub+zip".into(),
                source_id: slug.clone(),
                ..Default::default()
            });
            return Ok(Target { item, url: net::check_url(&epub).map_err(bad)?, access: Access::default() });
        }
        return Err(AppError::BadRequest("that address is not a book".into()));
    }
    for cat in store::list(db, uid)? {
        let Ok(root) = net::check_url(&cat.url) else { continue };
        if net::same_origin(&root, &u) {
            let full = store::get(db, uid, &cat.id)?.ok_or_else(|| AppError::NotFound("catalogue not found".into()))?;
            let (root, base) = catalog_access(&full).await?;
            let item = Item {
                id: format!("cat:{}:{}", cat.id, short_hash(u.as_str())),
                source: "catalog".into(),
                catalog_id: Some(cat.id.clone()),
                download: Some(u.to_string()),
                mime: String::new(),
                source_id: u.to_string(),
                ..Default::default()
            };
            let access = access_for(&root, &base, &u)?;
            return Ok(Target { item, url: u, access });
        }
    }
    Err(AppError::BadRequest("books are downloaded only from Project Gutenberg, Standard Ebooks or your catalogues".into()))
}

/// A file name for a downloaded book: `Author - Title.ext`, without
/// characters that are unsafe in a path or awkward on other systems.
pub fn download_name(title: &str, authors: &[String], ext: &str) -> String {
    let clean = |s: &str| -> String {
        let s: String = s.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).collect();
        crate::html::collapse(&s).trim_matches(|c: char| c == '.' || c == ' ' || c == '-').to_string()
    };
    let cut = |s: String, n: usize| -> String { if s.chars().count() > n { s.chars().take(n).collect::<String>().trim_end().to_string() } else { s } };
    let title = cut(clean(title), 100);
    let author = cut(clean(authors.first().map(String::as_str).unwrap_or("")), 60);
    let base = match (author.is_empty(), title.is_empty()) {
        (_, true) => "book".to_string(),
        (true, false) => title,
        (false, false) => format!("{author} - {title}"),
    };
    let ext: String = ext.chars().filter(|c| c.is_ascii_alphanumeric()).take(5).collect();
    format!("{base}.{}", if ext.is_empty() { "epub" } else { &ext })
}

/// The extension of a download from its declared type, the server's type,
/// the suggested name and the address.
fn ext_for(item_mime: &str, content_type: &str, suggested: Option<&str>, url: &url::Url) -> String {
    if opds::mime_rank(item_mime).is_some() {
        return opds::mime_ext(item_mime).into();
    }
    if opds::mime_rank(content_type).is_some() {
        return opds::mime_ext(content_type).into();
    }
    let from_name = |n: &str| Path::new(n).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).filter(|e| matches!(e.as_str(), "epub" | "cbz" | "txt" | "md" | "pdf"));
    suggested.and_then(from_name).or_else(|| url.path_segments().and_then(|mut s| s.next_back()).and_then(from_name)).unwrap_or_else(|| "epub".into())
}

/// Check the saved bytes look like the format.
fn sniff_ok(path: &Path, ext: &str) -> Result<(), String> {
    use std::io::Read;
    let mut head = [0u8; 512];
    let n = std::fs::File::open(path).and_then(|mut f| f.read(&mut head)).map_err(|e| e.to_string())?;
    let head = &head[..n];
    if n == 0 {
        return Err("the download is empty".into());
    }
    let ok = match ext {
        "epub" | "cbz" => head.starts_with(b"PK\x03\x04"),
        "pdf" => head.starts_with(b"%PDF"),
        _ => !String::from_utf8_lossy(head).to_ascii_lowercase().contains("<html"),
    };
    if ok { Ok(()) } else { Err("the source sent a web page instead of the book".into()) }
}

/// A `<meta http-equiv="refresh" content="0; url=…">` target (Standard
/// Ebooks answers a download with such a page carrying a download token).
pub fn meta_refresh(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let at = lower.find("http-equiv=\"refresh\"").or_else(|| lower.find("http-equiv='refresh'"))?;
    let tag_start = lower[..at].rfind('<')?;
    let tag_end = at + lower[at..].find('>')?;
    let tag = &html[tag_start..tag_end];
    let tl = tag.to_ascii_lowercase();
    let c = tl.find("content=")? + "content=".len();
    let quote = tag[c..].chars().next()?;
    let rest = &tag[c + 1..];
    let value = &rest[..rest.find(quote)?];
    let u = value.to_ascii_lowercase().find("url=")?;
    Some(value[u + 4..].trim().replace("&amp;", "&"))
}

/// Progress of a download job (for the window).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Job {
    pub job_id: String,
    pub item_id: String,
    pub title: String,
    /// `running`, `done` or `error`.
    pub state: String,
    pub received: u64,
    pub total: Option<u64>,
    pub error: Option<String>,
    pub book: Option<Json>,
    pub already: bool,
    /// The step running (`download`, `html`, `figures`, `pdf`, `reflow`).
    pub stage: String,
    #[serde(skip)]
    pub finished_at: Option<Instant>,
    /// The user who started it (only they can read it).
    #[serde(skip)]
    pub user_id: String,
}

fn jobs() -> &'static Mutex<HashMap<String, Job>> {
    static J: OnceLock<Mutex<HashMap<String, Job>>> = OnceLock::new();
    J.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn job(uid: &str, id: &str) -> Option<Job> {
    jobs().lock().unwrap_or_else(|e| e.into_inner()).get(id).filter(|j| j.user_id == uid).cloned()
}

pub fn job_update(id: &str, f: impl FnOnce(&mut Job)) {
    let mut j = jobs().lock().unwrap_or_else(|e| e.into_inner());
    j.retain(|_, v| v.finished_at.map(|t| t.elapsed() < Duration::from_secs(900)).unwrap_or(true));
    if let Some(job) = j.get_mut(id) {
        f(job);
    }
}

pub fn job_start(uid: &str, item_id: &str, title: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let mut j = jobs().lock().unwrap_or_else(|e| e.into_inner());
    j.insert(id.clone(), Job { job_id: id.clone(), item_id: item_id.into(), title: title.into(), state: "running".into(), user_id: uid.into(), ..Default::default() });
    id
}

/// Download a book into `~/Books` and add it to the library. Returns the
/// book and whether it was already there (then nothing is downloaded).
pub async fn download(db: &Db, uid: &str, home: &Path, target: Target, progress: &(dyn Fn(u64, Option<u64>) + Send + Sync)) -> Result<(BookRow, bool), AppError> {
    let source = target.item.source_key();
    let source_id = target.item.source_ref();
    if !source_id.is_empty() {
        if let Some(book_id) = store::downloaded_book(db, uid, &source, &source_id)? {
            if let Some(row) = crate::store::get(db, uid, &book_id)? {
                if Path::new(&row.path).exists() {
                    let row = library::index_file(db, uid, Path::new(&row.path)).await?;
                    return Ok((row, true));
                }
            }
        }
    }
    let dir = paths::books_dir(home);
    tokio::fs::create_dir_all(&dir).await.map_err(|e| AppError::Internal(format!("cannot create {}: {e}", dir.display())))?;
    let part = dir.join(format!(".reader-download-{}.part", uuid::Uuid::new_v4()));
    let mut got = net::download_to(&target.url, &target.access, &part, net::MAX_BOOK, progress).await.map_err(bad)?;
    let mut ext = ext_for(&target.item.mime, &got.content_type, got.suggested_name.as_deref(), &got.final_url);
    if got.content_type.contains("html") && got.bytes < 512 * 1024 {
        // A download page with a refresh to the real file, on the same host.
        let html = tokio::fs::read_to_string(&part).await.unwrap_or_default();
        let next = meta_refresh(&html).and_then(|r| got.final_url.join(&r).ok());
        match next {
            Some(n) if n.host_str() == got.final_url.host_str() && matches!(n.scheme(), "http" | "https") => {
                got = net::download_to(&n, &target.access, &part, net::MAX_BOOK, progress).await.map_err(bad)?;
                ext = ext_for(&target.item.mime, &got.content_type, got.suggested_name.as_deref(), &got.final_url);
            }
            _ => {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(AppError::BadRequest("the source sent a web page instead of the book".into()));
            }
        }
    }
    if let Err(e) = sniff_ok(&part, &ext) {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(AppError::BadRequest(e));
    }
    let name = if !target.item.title.trim().is_empty() {
        download_name(&target.item.title, &target.item.authors, &ext)
    } else if let Some(s) = got.suggested_name.as_deref() {
        let stem = Path::new(s).file_stem().and_then(|x| x.to_str()).unwrap_or("book");
        download_name(stem, &[], &ext)
    } else {
        let last = got.final_url.path_segments().and_then(|mut s| s.next_back()).map(crate::book::percent_decode).unwrap_or_default();
        let stem = Path::new(&last).file_stem().and_then(|x| x.to_str()).unwrap_or("book").to_string();
        download_name(&stem, &[], &ext)
    };
    let final_path: PathBuf = paths::unique_in(&dir, &name);
    if let Err(e) = tokio::fs::rename(&part, &final_path).await {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(AppError::Internal(format!("cannot save the book: {e}")));
    }
    let row = match library::index_file(db, uid, &final_path).await {
        Ok(r) => r,
        Err(e) => {
            let _ = tokio::fs::remove_file(&final_path).await;
            return Err(e);
        }
    };
    if !source_id.is_empty() {
        store::record_download(db, uid, &source, &source_id, &row.id, target.url.as_str())?;
    }
    crate::store::touch(db, uid, &row.id)?;
    let row = crate::store::get(db, uid, &row.id)?.unwrap_or(row);
    Ok((row, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn file_names_are_sanitized() {
        assert_eq!(download_name("I Malavoglia", &["Giovanni Verga".into()], "epub"), "Giovanni Verga - I Malavoglia.epub");
        assert_eq!(download_name("../../etc/passwd", &[], "epub"), "etc passwd.epub");
        assert_eq!(download_name("What? A \"title\": <yes>|no*", &["A/B".into()], "epub"), "A B - What A title yes no.epub");
        assert_eq!(download_name("  ...  ", &[], "txt"), "book.txt");
        assert_eq!(download_name("Città\u{0}\nnuova", &[], "e/p.ub"), "Città nuova.epub");
        let long = "x".repeat(400);
        let n = download_name(&long, &["y".repeat(300)], "epub");
        assert!(n.chars().count() <= 60 + 3 + 100 + 5, "{n}");
        assert!(!n.contains('/'));
    }

    #[test]
    fn language_order_and_codes() {
        let mk = |l: &str| Item { language: l.into(), id: l.into(), ..Default::default() };
        let mut v = vec![mk("fr"), mk("en"), mk("it"), mk(""), mk("it")];
        language_first(&mut v, "it");
        assert_eq!(v.iter().map(|i| i.language.as_str()).collect::<Vec<_>>(), vec!["it", "it", "en", "", "fr"]);
        assert_eq!(lang_code("it-IT"), "it");
        assert_eq!(lang_code("pt_BR.UTF-8"), "pt");
        assert_eq!(lang_code(""), "");
        assert_eq!(lang_code("x"), "");
    }

    #[test]
    fn standard_ebooks_refresh_page() {
        let html = r#"<html><head><meta http-equiv="refresh" content="0; url=/ebooks/a/b/downloads/a_b.epub?download-token=1.abc&amp;x=1" /></head></html>"#;
        assert_eq!(meta_refresh(html).as_deref(), Some("/ebooks/a/b/downloads/a_b.epub?download-token=1.abc&x=1"));
        assert_eq!(meta_refresh("<html></html>"), None);
        assert_eq!(standard_epub_url("leo-tolstoy/war-and-peace/louise-maude"), "https://standardebooks.org/ebooks/leo-tolstoy/war-and-peace/louise-maude/downloads/leo-tolstoy_war-and-peace_louise-maude.epub");
    }

    #[test]
    fn cover_routes_and_access() {
        let i = Item { cover: Some("https://www.gutenberg.org/cache/epub/1/pg1.cover.medium.jpg".into()), ..Default::default() };
        assert_eq!(cover_route(&i).unwrap(), "/api/reader/discover/cover?u=https%3A%2F%2Fwww.gutenberg.org%2Fcache%2Fepub%2F1%2Fpg1.cover.medium.jpg");
        let root = url::Url::parse("http://192.168.1.5:8080/opds").unwrap();
        let base = Access { lan: true, auth: Some(("a".into(), "b".into())) };
        let same = access_for(&root, &base, &url::Url::parse("http://192.168.1.5:8080/get/1").unwrap()).unwrap();
        assert!(same.lan && same.auth.is_some());
        let other = access_for(&root, &base, &url::Url::parse("https://cdn.example.org/1.epub").unwrap()).unwrap();
        assert!(!other.lan && other.auth.is_none(), "credentials never go to another host");
        assert!(access_for(&root, &base, &url::Url::parse("http://10.0.0.2/x").unwrap()).is_err());
    }

    #[tokio::test]
    async fn targets_from_ids_and_urls() {
        let db = crate::store::tests::test_db();
        let t = resolve_target(&db, "u", Some("gutenberg:1012"), None).await.unwrap();
        assert_eq!(t.url.as_str(), "https://www.gutenberg.org/ebooks/1012.epub3.images");
        assert_eq!((t.item.source_key(), t.item.source_ref()), ("gutenberg".to_string(), "1012".to_string()));
        let t = resolve_target(&db, "u", None, Some("https://www.gutenberg.org/ebooks/2000")).await.unwrap();
        assert_eq!(t.url.as_str(), "https://www.gutenberg.org/ebooks/2000.epub3.images");
        let t = resolve_target(&db, "u", Some("standard:ann-radcliffe/the-italian"), None).await.unwrap();
        assert!(t.url.as_str().ends_with("/ann-radcliffe/the-italian/downloads/ann-radcliffe_the-italian.epub"));
        let t = resolve_target(&db, "u", None, Some("https://standardebooks.org/ebooks/ann-radcliffe/the-italian")).await.unwrap();
        assert_eq!(t.item.source_ref(), "ann-radcliffe/the-italian");
        assert!(resolve_target(&db, "u", Some("standard:../x"), None).await.is_err());
        assert!(resolve_target(&db, "u", None, Some("https://example.org/book.epub")).await.is_err());
        assert!(resolve_target(&db, "u", None, Some("http://127.0.0.1/book.epub")).await.is_err());
        assert!(resolve_target(&db, "u", Some("cat:x:y"), None).await.is_err());
    }

    /// A one-shot HTTP server on 127.0.0.1 answering every request with `body`.
    async fn serve(body: Vec<u8>, content_type: &'static str, send_length: bool) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    let len = if send_length { format!("Content-Length: {}\r\n", body.len()) } else { String::new() };
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\n{len}Connection: close\r\n\r\n");
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn download_size_limit() {
        let dir = tempfile::tempdir().unwrap();
        let lan = Access { lan: true, auth: None };
        let noop = |_: u64, _: Option<u64>| {};
        // Declared too large: refused before reading.
        let base = serve(vec![b'x'; 4096], "application/epub+zip", true).await;
        let u = url::Url::parse(&format!("{base}/a.epub")).unwrap();
        let dest = dir.path().join("a.part");
        let err = net::download_to(&u, &lan, &dest, 1000, &noop).await.unwrap_err();
        assert!(err.contains("too large"), "{err}");
        assert!(!dest.exists());
        // No length header: stopped while streaming, the partial file removed.
        let base = serve(vec![b'x'; 70_000], "application/epub+zip", false).await;
        let u = url::Url::parse(&format!("{base}/b.epub")).unwrap();
        let err = net::download_to(&u, &lan, &dest, 50_000, &noop).await.unwrap_err();
        assert!(err.contains("too large"), "{err}");
        assert!(!dest.exists());
        // Within the limit: saved, progress reported.
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let s2 = seen.clone();
        let track = move |r: u64, _t: Option<u64>| s2.store(r, std::sync::atomic::Ordering::SeqCst);
        let got = net::download_to(&u, &lan, &dest, 100_000, &track).await.unwrap();
        assert_eq!(got.bytes, 70_000);
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 70_000);
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), 70_000);
        // The built-in (public) client refuses the same local server.
        assert!(net::download_to(&u, &Access::default(), &dir.path().join("c.part"), 100_000, &noop).await.is_err());
    }

    #[tokio::test]
    async fn catalog_download_end_to_end() {
        // An EPUB served by a "LAN" catalogue lands in ~/Books, joins the
        // library, is recorded, and a second download finds it.
        let home = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let epub = crate::book::tests::sample_epub(src.path(), "s.epub");
        let bytes = std::fs::read(&epub).unwrap();
        let base = serve(bytes, "application/epub+zip", true).await;
        crypto::use_test_key();
        let db = crate::store::tests::test_db();
        let cat = store::insert(&db, "u", "Home", &format!("{base}/opds"), "", "", "").unwrap();
        let entry = opds::Entry {
            id: "urn:x:1".into(),
            title: "The Test Book".into(),
            authors: vec!["Ann Author".into()],
            acquisition: Some(opds::Acquisition { url: format!("{base}/get/1.epub"), mime: "application/epub+zip".into(), length: None }),
            ..Default::default()
        };
        let item = item_from_entry(&cat.id, &entry);
        remember(std::slice::from_ref(&item));
        let t = resolve_target(&db, "u", Some(&item.id), None).await.unwrap();
        assert!(t.access.lan);
        let (row, already) = download(&db, "u", home.path(), t, &|_, _| {}).await.unwrap();
        assert!(!already);
        assert_eq!(row.title, "The Test Book");
        assert!(row.path.ends_with("Books/Ann Author - The Test Book.epub"), "{}", row.path);
        let t = resolve_target(&db, "u", Some(&item.id), None).await.unwrap();
        let (again, already) = download(&db, "u", home.path(), t, &|_, _| {}).await.unwrap();
        assert!(already);
        assert_eq!(again.id, row.id);
        assert_eq!(std::fs::read_dir(home.path().join("Books")).unwrap().count(), 1, "no second copy, no partial file");
        let r = Results { items: vec![item.clone()], ..Default::default() };
        let v = results_json(&db, "u", &r).unwrap();
        assert_eq!(v["items"][0]["in_library"], json!(row.id));
    }

    #[tokio::test]
    async fn html_instead_of_a_book_is_refused() {
        let home = tempfile::tempdir().unwrap();
        let base = serve(b"<html><body>Sign in</body></html>".to_vec(), "text/html", true).await;
        crypto::use_test_key();
        let db = crate::store::tests::test_db();
        let cat = store::insert(&db, "u", "Home", &format!("{base}/opds"), "", "", "").unwrap();
        let t = resolve_target(&db, "u", None, Some(&format!("{base}/get/2.epub"))).await.unwrap();
        assert_eq!(t.item.catalog_id.as_deref(), Some(cat.id.as_str()));
        let err = download(&db, "u", home.path(), t, &|_, _| {}).await.unwrap_err();
        assert!(format!("{err:?}").contains("web page"), "{err:?}");
        assert_eq!(std::fs::read_dir(home.path().join("Books")).unwrap().count(), 0);
    }

    /// Live checks (network): `cargo test -p shiny-reader-plugin -- --ignored live`.
    #[tokio::test]
    #[ignore]
    async fn live_gutenberg_and_standard_ebooks() {
        let db = crate::store::tests::test_db();
        let r = browse(&db, "u", &Query { source: "gutenberg".into(), lang: "it".into(), ..Default::default() }).await.unwrap();
        assert!(!r.items.is_empty(), "Gutenberg answered nothing");
        println!("gutenberg via {}: {} items, first {:?}", r.via, r.items.len(), r.items[0].title);
        let r = browse(&db, "u", &Query { source: "standard".into(), lang: "en".into(), ..Default::default() }).await.unwrap();
        assert!(!r.items.is_empty(), "Standard Ebooks answered nothing");
        assert!(r.items.iter().all(|i| i.download.is_some()));
        println!("standard: {} items, first {:?}", r.items.len(), r.items[0].title);
        // One book, through the download page and its token.
        let home = tempfile::tempdir().unwrap();
        let t = resolve_target(&db, "u", Some(&r.items[0].id), None).await.unwrap();
        let (row, already) = download(&db, "u", home.path(), t, &|_, _| {}).await.unwrap();
        assert!(!already);
        assert_eq!(row.format, "epub");
        println!("downloaded {} to {}", row.title, row.path);
    }
}
