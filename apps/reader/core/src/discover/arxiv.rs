//! arXiv in Discover: search and list papers through the arXiv API, save a
//! paper's HTML version as a book (or its PDF, reflowed), BibTeX, and the
//! categories a user follows.
//!
//! arXiv's terms for automated access: at most one request every three
//! seconds, small pages, a descriptive User-Agent, no bulk downloads. Every
//! request to arXiv from this process (API, HTML pages, figures, PDFs) waits
//! its turn at one shared [`RateLimiter`]; API answers are cached ten
//! minutes; one paper is saved at a time, on the user's request.
//!
//! Endpoints (checked 2026-12-05):
//! - `https://export.arxiv.org/api/query` (Atom; `http://` answers 301 to
//!   it): `search_query` with `ti:`, `au:`, `abs:`, `cat:` (wildcards such as
//!   `cat:math*` work), `all:`; `id_list`; `sortBy` `submittedDate` or
//!   `relevance`; `start`, `max_results`.
//! - `https://arxiv.org/html/<id>[vN]`: the LaTeXML HTML version (MathML,
//!   figures beside it under `<id>vN/`), 404 when there is none.
//! - `https://arxiv.org/pdf/<id>[vN]`: the PDF.
//! - `https://arxiv.org/bibtex/<id>` exists, but BibTeX is built here from the
//!   metadata (no extra request).
//!
//! Licences vary from paper to paper: papers are saved for personal reading
//! only, never redistributed.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value as Json};
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_text;

use super::{net, Item, Query, Results};

pub const API: &str = "https://export.arxiv.org/api/query";
pub const HOSTS: &[&str] = &["arxiv.org", "export.arxiv.org", "www.arxiv.org"];
/// arXiv asks for no more than one request every three seconds.
pub const INTERVAL: Duration = Duration::from_secs(3);
/// Results per page (small pages, as arXiv asks).
pub const PAGE: u32 = 20;
const API_TIMEOUT: Duration = Duration::from_secs(30);

/// Archives and categories offered in the window (names are translated
/// there; these English ones are for the assistant).
pub const CATEGORIES: &[(&str, &str)] = &[
    ("cs.AI", "Artificial Intelligence"),
    ("cs.LG", "Machine Learning"),
    ("cs.CL", "Computation and Language"),
    ("cs.CV", "Computer Vision and Pattern Recognition"),
    ("cs.RO", "Robotics"),
    ("cs.CR", "Cryptography and Security"),
    ("cs.SE", "Software Engineering"),
    ("cs.DS", "Data Structures and Algorithms"),
    ("cs.HC", "Human-Computer Interaction"),
    ("cs", "Computer Science (all)"),
    ("stat.ML", "Machine Learning (Statistics)"),
    ("stat", "Statistics (all)"),
    ("math", "Mathematics (all)"),
    ("math.CO", "Combinatorics"),
    ("math.NT", "Number Theory"),
    ("math.PR", "Probability"),
    ("math.OC", "Optimization and Control"),
    ("physics", "Physics (all)"),
    ("astro-ph", "Astrophysics"),
    ("cond-mat", "Condensed Matter"),
    ("hep-th", "High Energy Physics - Theory"),
    ("quant-ph", "Quantum Physics"),
    ("gr-qc", "General Relativity and Quantum Cosmology"),
    ("q-bio", "Quantitative Biology"),
    ("q-fin", "Quantitative Finance"),
    ("econ", "Economics"),
    ("eess", "Electrical Engineering and Systems Science"),
];

/// A category the user or the assistant names: a code (`cs.lg` → `cs.LG`)
/// or an English name ("machine learning" → `cs.LG`).
pub fn resolve_category(raw: &str) -> String {
    let r = raw.trim();
    if let Some((c, _)) = CATEGORIES.iter().find(|(c, _)| c.eq_ignore_ascii_case(r)) {
        return c.to_string();
    }
    let l = r.to_lowercase();
    if let Some((c, _)) = CATEGORIES.iter().find(|(_, n)| n.to_lowercase() == l).or_else(|| CATEGORIES.iter().find(|(_, n)| n.to_lowercase().starts_with(&l))) {
        return c.to_string();
    }
    // `cs.lg` → `cs.LG` (sub-category codes are upper case in most archives).
    match r.split_once('.') {
        Some((a, b)) if b.len() == 2 => format!("{}.{}", a.to_lowercase(), b.to_uppercase()),
        _ => r.to_string(),
    }
}

/// Archives with sub-categories: `cat:<archive>*` covers them all.
const ARCHIVES: &[&str] = &["cs", "stat", "math", "physics", "astro-ph", "cond-mat", "q-bio", "q-fin", "econ", "eess", "nlin"];

/* ── Rate limiter ─────────────────────────────────────────── */

/// One request at a time, at least `interval` apart.
pub struct RateLimiter {
    interval: Duration,
    next: tokio::sync::Mutex<Option<Instant>>,
}

impl RateLimiter {
    pub const fn new(interval: Duration) -> Self {
        RateLimiter { interval, next: tokio::sync::Mutex::const_new(None) }
    }

    /// Wait for this request's turn. Waiters queue on the lock, so turns are
    /// handed out one by one.
    pub async fn acquire(&self) {
        let mut next = self.next.lock().await;
        if let Some(t) = *next {
            let now = Instant::now();
            if t > now {
                tokio::time::sleep(t - now).await;
            }
        }
        *next = Some(Instant::now() + self.interval);
    }
}

pub fn limiter() -> &'static RateLimiter {
    static L: RateLimiter = RateLimiter::new(INTERVAL);
    &L
}

/// Whether `u` is an arXiv address.
pub fn is_arxiv_host(u: &url::Url) -> bool {
    let h = u.host_str().unwrap_or("").to_ascii_lowercase();
    HOSTS.contains(&h.as_str()) && matches!(u.scheme(), "https" | "http")
}

/// GET from arXiv, after waiting for the turn: `(status, bytes, final url, content type)`.
/// A 404 is returned (the caller decides), other failures are errors.
pub async fn get(u: &url::Url, accept: &str, timeout: Duration, max: usize) -> Result<(u16, Vec<u8>, url::Url, String), String> {
    if !is_arxiv_host(u) {
        return Err("only arxiv.org is fetched for arXiv".into());
    }
    limiter().acquire().await;
    let resp = net::public_client()
        .get(u.clone())
        .header(reqwest::header::ACCEPT, accept)
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| net::describe(&e, u))?;
    let status = resp.status().as_u16();
    let final_url = resp.url().clone();
    if !is_arxiv_host(&final_url) {
        return Err("arXiv redirected away from arxiv.org".into());
    }
    let ct = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    if status == 404 {
        return Ok((404, Vec::new(), final_url, ct));
    }
    if !(200..300).contains(&status) {
        return Err(format!("arxiv.org answered HTTP {status}"));
    }
    let body = net::read_capped(resp, max).await?;
    Ok((status, body, final_url, ct))
}

/* ── Ids ──────────────────────────────────────────────────── */

/// `(id, version)` from what a user or the API gives: `2612.06311`,
/// `2612.06311v2`, `arXiv:2612.06311`, an abs/pdf/html address, or an old
/// style id (`hep-th/9711200`).
pub fn parse_id(raw: &str) -> Option<(String, Option<String>)> {
    let mut s = raw.trim();
    for p in ["arxiv:", "arXiv:", "ARXIV:"] {
        if let Some(r) = s.strip_prefix(p) {
            s = r.trim();
        }
    }
    if s.contains("://") || s.starts_with("arxiv.org") || s.starts_with("www.arxiv.org") || s.starts_with("export.arxiv.org") {
        let u = url::Url::parse(if s.contains("://") { s.to_string() } else { format!("https://{s}") }.as_str()).ok()?;
        if !HOSTS.contains(&u.host_str()?.to_ascii_lowercase().as_str()) {
            return None;
        }
        let path = u.path().trim_start_matches('/');
        let rest = ["abs/", "pdf/", "html/", "format/", "bibtex/"].iter().find_map(|p| path.strip_prefix(p))?;
        let rest = rest.trim_end_matches('/').trim_end_matches(".pdf");
        return parse_id(rest);
    }
    let (body, version) = match s.rfind('v') {
        Some(i) if i > 0 && s[i + 1..].chars().all(|c| c.is_ascii_digit()) && !s[i + 1..].is_empty() && s[..i].ends_with(|c: char| c.is_ascii_digit()) => {
            (&s[..i], Some(s[i..].to_string()))
        }
        _ => (s, None),
    };
    let new_style = {
        let (a, b) = body.split_once('.').unwrap_or(("", ""));
        a.len() == 4 && a.chars().all(|c| c.is_ascii_digit()) && (4..=5).contains(&b.len()) && b.chars().all(|c| c.is_ascii_digit())
    };
    let old_style = {
        let (a, b) = body.split_once('/').unwrap_or(("", ""));
        let arch = a.split('.').next().unwrap_or("");
        !arch.is_empty() && arch.chars().all(|c| c.is_ascii_lowercase() || c == '-') && b.len() == 7 && b.chars().all(|c| c.is_ascii_digit())
    };
    (new_style || old_style).then(|| (body.to_string(), version))
}

/* ── Papers ───────────────────────────────────────────────── */

/// One paper from the API.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Paper {
    pub id: String,
    /// `v1`, `v2`…
    pub version: String,
    pub title: String,
    pub authors: Vec<String>,
    pub summary: String,
    /// `YYYY-MM-DD` of the first version.
    pub published: String,
    /// `YYYY-MM-DD` of this version.
    pub updated: String,
    pub categories: Vec<String>,
    pub primary: String,
    pub comment: String,
    pub journal_ref: String,
    pub doi: String,
}

impl Paper {
    pub fn abs_url(&self) -> String {
        format!("https://arxiv.org/abs/{}{}", self.id, self.version)
    }
    pub fn pdf_url(&self) -> String {
        format!("https://arxiv.org/pdf/{}{}", self.id, self.version)
    }
    pub fn html_url(&self) -> String {
        format!("https://arxiv.org/html/{}{}", self.id, self.version)
    }

    pub fn item(&self) -> Item {
        Item {
            id: format!("arxiv:{}", self.id),
            source: "arxiv".into(),
            title: self.title.clone(),
            authors: self.authors.clone(),
            language: "en".into(),
            summary: self.summary.clone(),
            subjects: self.categories.clone(),
            published: self.published.clone(),
            download: Some(self.html_url()),
            mime: "text/html".into(),
            page: Some(self.abs_url()),
            source_id: self.id.clone(),
            arxiv: Some(ArxivInfo {
                version: self.version.clone(),
                updated: self.updated.clone(),
                primary: self.primary.clone(),
                comment: self.comment.clone(),
                journal_ref: self.journal_ref.clone(),
                doi: self.doi.clone(),
                pdf_url: self.pdf_url(),
                html_url: self.html_url(),
                bibtex: bibtex(self),
            }),
            ..Default::default()
        }
    }
}

/// The arXiv part of a Discover item.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ArxivInfo {
    pub version: String,
    pub updated: String,
    pub primary: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub comment: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub journal_ref: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub doi: String,
    pub pdf_url: String,
    pub html_url: String,
    pub bibtex: String,
}

fn collapse(s: &str) -> String {
    crate::html::collapse(s)
}

/// Parse an API answer: the papers and the total number of matches.
pub fn parse_atom(xml: &str) -> Result<(Vec<Paper>, u64), String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| format!("arXiv sent an unreadable answer ({e})"))?;
    let root = doc.root_element();
    let local = |n: &roxmltree::Node<'_, '_>| n.tag_name().name().to_string();
    let text = |n: &roxmltree::Node<'_, '_>| collapse(&n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect::<String>());
    let total = root.children().find(|n| local(n) == "totalResults").map(|n| text(&n)).and_then(|t| t.parse().ok()).unwrap_or(0);
    let mut out = Vec::new();
    for e in root.children().filter(|n| n.is_element() && local(n) == "entry") {
        let child = |name: &str| e.children().find(|n| n.is_element() && local(n) == name);
        let raw_id = child("id").map(|n| text(&n)).unwrap_or_default();
        if raw_id.contains("/api/errors") {
            let msg = child("summary").map(|n| text(&n)).unwrap_or_else(|| "arXiv refused the query".into());
            return Err(format!("arXiv: {msg}"));
        }
        let Some((id, version)) = parse_id(&raw_id) else { continue };
        let date = |name: &str| child(name).map(|n| text(&n).chars().take(10).collect::<String>()).unwrap_or_default();
        let categories: Vec<String> = e
            .children()
            .filter(|n| n.is_element() && local(n) == "category")
            .filter_map(|n| n.attribute("term").map(str::to_string))
            .fold(Vec::new(), |mut acc, c| {
                if !acc.contains(&c) {
                    acc.push(c);
                }
                acc
            });
        let primary = child("primary_category").and_then(|n| n.attribute("term").map(str::to_string)).unwrap_or_else(|| categories.first().cloned().unwrap_or_default());
        out.push(Paper {
            id,
            version: version.unwrap_or_default(),
            title: child("title").map(|n| text(&n)).unwrap_or_default(),
            authors: e
                .children()
                .filter(|n| n.is_element() && local(n) == "author")
                .filter_map(|a| a.children().find(|n| n.is_element() && local(n) == "name").map(|n| text(&n)))
                .filter(|s| !s.is_empty())
                .collect(),
            summary: child("summary").map(|n| text(&n)).unwrap_or_default(),
            published: date("published"),
            updated: date("updated"),
            categories,
            primary,
            comment: child("comment").map(|n| text(&n)).unwrap_or_default(),
            journal_ref: child("journal_ref").map(|n| text(&n)).unwrap_or_default(),
            doi: child("doi").map(|n| text(&n)).unwrap_or_default(),
        });
    }
    Ok((out, total))
}

/* ── Queries ──────────────────────────────────────────────── */

/// The `cat:` term of a category or archive.
pub fn category_term(cat: &str) -> Option<String> {
    let c = cat.trim();
    if c.is_empty() || !c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-') {
        return None;
    }
    Some(if ARCHIVES.contains(&c) { format!("cat:{c}*") } else { format!("cat:{c}") })
}

fn words_term(field: &str, text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    // A quoted phrase stays a phrase; otherwise every word must match.
    let cleaned: String = t.chars().map(|c| if c.is_alphanumeric() || c == '"' || c == '-' || c == '.' || c == '\'' { c } else { ' ' }).collect();
    if cleaned.starts_with('"') && cleaned.ends_with('"') && cleaned.len() > 2 {
        return Some(format!("{field}:{cleaned}"));
    }
    let words: Vec<String> = cleaned.replace('"', " ").split_whitespace().map(|w| format!("{field}:{w}")).collect();
    (!words.is_empty()).then(|| if words.len() == 1 { words[0].clone() } else { format!("({})", words.join(" AND ")) })
}

/// `search_query` for keywords (in `field`: `all`, `ti`, `abs`, `au`), an
/// author and a category.
pub fn search_query(query: &str, field: &str, author: &str, category: &str) -> Option<String> {
    let field = match field {
        "ti" | "title" => "ti",
        "abs" | "abstract" => "abs",
        "au" | "author" => "au",
        _ => "all",
    };
    let mut parts = Vec::new();
    if let Some(q) = words_term(field, query) {
        parts.push(q);
    }
    let a = author.trim();
    if !a.is_empty() {
        let name: String = a.chars().filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '\'').collect();
        let name = collapse(&name);
        if !name.is_empty() {
            parts.push(if name.contains(' ') { format!("au:\"{name}\"") } else { format!("au:{name}") });
        }
    }
    if let Some(c) = category_term(category) {
        parts.push(c);
    }
    (!parts.is_empty()).then(|| parts.join(" AND "))
}

/// The API address of a search.
pub fn api_url(search: &str, sort: &str, start: u32, max: u32) -> String {
    let mut u = url::Url::parse(API).expect("constant URL");
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("search_query", search);
        if sort == "relevance" {
            q.append_pair("sortBy", "relevance");
        } else {
            q.append_pair("sortBy", "submittedDate");
        }
        q.append_pair("sortOrder", "descending");
        q.append_pair("start", &start.to_string());
        q.append_pair("max_results", &max.clamp(1, 50).to_string());
    }
    u.to_string()
}

async fn api_get(url: &str) -> Result<(Vec<Paper>, u64), String> {
    let key = format!("arxiv|{url}");
    let body = match super::cache_get(&key) {
        Some((b, _)) => b,
        None => {
            let u = url::Url::parse(url).map_err(|e| e.to_string())?;
            let (status, body, final_url, _) = get(&u, "application/atom+xml", API_TIMEOUT, net::MAX_FEED).await?;
            if status == 404 {
                return Err("arXiv answered HTTP 404".into());
            }
            super::cache_put(&key, &body, final_url.as_str());
            body
        }
    };
    parse_atom(&String::from_utf8_lossy(&body))
}

/// Papers by id (`id_list`).
pub async fn fetch_paper(id: &str) -> Result<Paper, String> {
    let (id, version) = parse_id(id).ok_or_else(|| format!("not an arXiv id: {id}"))?;
    let mut u = url::Url::parse(API).expect("constant URL");
    u.query_pairs_mut().append_pair("id_list", &format!("{id}{}", version.clone().unwrap_or_default())).append_pair("max_results", "1");
    let (papers, _) = api_get(u.as_str()).await?;
    papers.into_iter().find(|p| p.id == id).ok_or_else(|| format!("arXiv has no paper {id}"))
}

/// Browse arXiv: a search (keywords, author) or the latest in a category.
pub async fn browse(db: &Db, uid: &str, q: &Query) -> Result<Results, AppError> {
    let follows = follows(db, uid)?;
    let mut category = q.category.clone().unwrap_or_default();
    if q.query.trim().is_empty() && q.author.trim().is_empty() && category.is_empty() {
        category = follows.first().cloned().unwrap_or_else(|| "cs.AI".into());
    }
    let search = search_query(&q.query, &q.field, &q.author, &category).ok_or_else(|| AppError::BadRequest("search arXiv by words, author or category".into()))?;
    let searching = !q.query.trim().is_empty() || !q.author.trim().is_empty();
    let sort = if q.sort.is_empty() { if searching { "relevance" } else { "latest" } } else { q.sort.as_str() };
    let page = q.page.max(1);
    let per = if q.limit > 0 { q.limit.min(50) } else { PAGE };
    let start = (page - 1) * per;
    let (papers, total) = api_get(&api_url(&search, sort, start, per)).await.map_err(AppError::BadRequest)?;
    remember(&papers);
    let items: Vec<Item> = papers.iter().map(Paper::item).collect();
    let more = (start + papers.len() as u32) < total.min(10_000) as u32 && !papers.is_empty();
    Ok(Results {
        source: "arxiv".into(),
        title: "arXiv".into(),
        items,
        list: if searching { String::new() } else { category.clone() },
        next_page: more.then_some(page + 1),
        searchable: true,
        via: "arxiv-api".into(),
        category,
        sort: sort.to_string(),
        total: Some(total),
        follows,
        ..Default::default()
    })
}

/* ── BibTeX ───────────────────────────────────────────────── */

fn bib_escape(s: &str) -> String {
    s.replace('&', "\\&").replace('%', "\\%").replace('#', "\\#")
}

/// A BibTeX entry from the metadata (the form arXiv's own `/bibtex/` gives).
pub fn bibtex(p: &Paper) -> String {
    let year: String = p.published.chars().take(4).collect();
    let last = p.authors.first().and_then(|a| a.split_whitespace().last()).unwrap_or("arxiv");
    let ascii = |s: &str| -> String { s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase() };
    const SMALL: &[&str] = &["a", "an", "the", "on", "of", "for", "and", "in", "to", "with"];
    let first_word = p.title.split_whitespace().map(ascii).find(|w| !w.is_empty() && !SMALL.contains(&w.as_str())).unwrap_or_default();
    let key = format!("{}{}{}", ascii(last), year, first_word);
    let mut out = format!("@misc{{{key},\n");
    out.push_str(&format!("      title={{{}}},\n", bib_escape(&p.title)));
    out.push_str(&format!("      author={{{}}},\n", bib_escape(&p.authors.join(" and "))));
    out.push_str(&format!("      year={{{year}}},\n"));
    out.push_str(&format!("      eprint={{{}}},\n", p.id));
    out.push_str("      archivePrefix={arXiv},\n");
    if !p.primary.is_empty() {
        out.push_str(&format!("      primaryClass={{{}}},\n", p.primary));
    }
    if !p.doi.is_empty() {
        out.push_str(&format!("      doi={{{}}},\n", p.doi));
    }
    if !p.journal_ref.is_empty() {
        out.push_str(&format!("      note={{{}}},\n", bib_escape(&p.journal_ref)));
    }
    out.push_str(&format!("      url={{https://arxiv.org/abs/{}}},\n}}", p.id));
    out
}

/* ── Followed categories ──────────────────────────────────── */

pub fn follows(db: &Db, uid: &str) -> Result<Vec<String>, AppError> {
    let rows = db.query("SELECT category FROM reader_arxiv_follows WHERE user_id = ?1 ORDER BY created_at, category", &[Value::text(uid)])?;
    Ok(rows.iter().map(|r| as_text(&r[0])).collect())
}

/// Follow or stop following a category; returns the list.
pub fn set_follow(db: &Db, uid: &str, category: &str, follow: bool) -> Result<Vec<String>, AppError> {
    let c = category.trim();
    if category_term(c).is_none() {
        return Err(AppError::BadRequest(format!("not an arXiv category: {category}")));
    }
    if follow {
        db.execute("INSERT OR IGNORE INTO reader_arxiv_follows (user_id, category) VALUES (?1, ?2)", &[Value::text(uid), Value::text(c)])?;
    } else {
        db.execute("DELETE FROM reader_arxiv_follows WHERE user_id = ?1 AND category = ?2", &[Value::text(uid), Value::text(c)])?;
    }
    follows(db, uid)
}

pub fn categories_json() -> Json {
    Json::Array(CATEGORIES.iter().map(|(c, n)| json!({ "id": c, "name": n })).collect())
}

/// Paper metadata as last seen in a search, else from the API.
pub async fn paper_for(id: &str) -> Result<Paper, String> {
    let (bare, version) = parse_id(id).ok_or_else(|| format!("not an arXiv id: {id}"))?;
    if let Some(p) = known().lock().unwrap_or_else(|e| e.into_inner()).get(&bare).cloned() {
        if version.is_none() || Some(&p.version) == version.as_ref() {
            return Ok(p);
        }
    }
    let p = fetch_paper(id).await?;
    remember(std::slice::from_ref(&p));
    Ok(p)
}

fn known() -> &'static std::sync::Mutex<HashMap<String, Paper>> {
    static K: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Paper>>> = std::sync::OnceLock::new();
    K.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

pub fn remember(papers: &[Paper]) {
    let mut k = known().lock().unwrap_or_else(|e| e.into_inner());
    if k.len() > 2000 {
        k.clear();
    }
    for p in papers {
        k.insert(p.id.clone(), p.clone());
    }
}

/* ── Saving a paper ───────────────────────────────────────── */

/// Where papers are saved: `~/Books/Papers` (inside the library, so they are
/// books like any other; the "Papers" filter shows them).
pub fn papers_dir(home: &std::path::Path) -> std::path::PathBuf {
    crate::paths::books_dir(home).join("Papers")
}

/// Largest HTML page and figure fetched, and all figures of one paper.
const MAX_PAGE: usize = 40 * 1024 * 1024;
const MAX_FIGURE: usize = 12 * 1024 * 1024;
const MAX_FIGURES_TOTAL: usize = 160 * 1024 * 1024;

fn bad(e: String) -> AppError {
    AppError::BadRequest(e)
}

fn mime_of(name: &str, ct: &str) -> Option<&'static str> {
    let ct = ct.split(';').next().unwrap_or("").trim();
    Some(match ct {
        "image/png" => "image/png",
        "image/jpeg" | "image/jpg" => "image/jpeg",
        "image/gif" => "image/gif",
        "image/webp" => "image/webp",
        "image/svg+xml" => "image/svg+xml",
        _ => match name.rsplit('.').next().unwrap_or("") {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            _ => return None,
        },
    })
}

/// Save a paper in the library: its HTML version as a book (figures and
/// formulas kept, offline), or, without one (or with `pdf_only`), its PDF,
/// reflowed unless `pdf_only`. Returns the book and whether it was already
/// there. `stage` names the step for the window (`html`, `figures`, `pdf`,
/// `reflow`); `progress` counts figures, bytes or pages.
pub async fn save(
    db: &Db,
    uid: &str,
    home: &std::path::Path,
    id: &str,
    pdf_only: bool,
    stage: &(dyn Fn(&str) + Send + Sync),
    progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
) -> Result<(crate::store::BookRow, bool), AppError> {
    use super::store as dl;
    use crate::{library, paths};
    let paper = paper_for(id).await.map_err(bad)?;
    for source in if pdf_only { vec!["arxiv-pdf", "arxiv"] } else { vec!["arxiv"] } {
        if let Some(book_id) = dl::downloaded_book(db, uid, source, &paper.id)? {
            if let Some(row) = crate::store::get(db, uid, &book_id)? {
                if std::path::Path::new(&row.path).exists() && (!pdf_only || row.format == "pdf") {
                    crate::store::touch(db, uid, &row.id)?;
                    return Ok((row, true));
                }
            }
        }
    }
    let dir = papers_dir(home);
    tokio::fs::create_dir_all(&dir).await.map_err(|e| AppError::Internal(format!("cannot create {}: {e}", dir.display())))?;
    if !pdf_only {
        stage("html");
        let hu = url::Url::parse(&paper.html_url()).map_err(|e| AppError::Internal(e.to_string()))?;
        let (status, body, final_url, ct) = get(&hu, "text/html", Duration::from_secs(90), MAX_PAGE).await.map_err(bad)?;
        let prepared = if status == 404 || !ct.contains("html") { None } else { super::arxiv_html::prepare(&String::from_utf8_lossy(&body), &final_url).ok() };
        drop(body);
        if let Some(prep) = prepared {
            stage("figures");
            let n = prep.figures.len() as u64;
            progress(0, Some(n.max(1)));
            let mut images = Vec::new();
            let mut total = 0usize;
            for (k, f) in prep.figures.iter().enumerate() {
                if total < MAX_FIGURES_TOTAL {
                    if let Ok((200..=299, bytes, _, ct)) = get(&f.url, "image/avif,image/webp,image/png,image/jpeg,image/*;q=0.8", Duration::from_secs(60), MAX_FIGURE).await {
                        if let Some(mime) = mime_of(&f.name, &ct) {
                            total += bytes.len();
                            images.push(crate::epub_write::PackageImage { name: f.name.clone(), mime: mime.into(), bytes });
                        }
                    }
                }
                progress(k as u64 + 1, Some(n.max(1)));
            }
            let title = if paper.title.is_empty() { prep.title.clone() } else { paper.title.clone() };
            let meta = crate::epub_write::PackageMeta {
                title: title.clone(),
                authors: paper.authors.clone(),
                language: "en".into(),
                identifier: format!("arXiv:{}{}", paper.id, paper.version),
                date: paper.published.clone(),
                description: paper.summary.clone(),
                subjects: paper.categories.clone(),
                source: paper.abs_url(),
                rights: "Saved from arXiv.org for personal reading; the licence is the one the authors chose (see the abstract page). Do not redistribute.".into(),
            };
            let name = super::download_name(&format!("{title} (arXiv {})", paper.id.replace('/', "-")), &paper.authors, "epub");
            let dest = paths::unique_in(&dir, &name);
            let d2 = dest.clone();
            let (chapters, toc) = (prep.chapters, prep.toc);
            tokio::task::spawn_blocking(move || crate::epub_write::write(&d2, &meta, &chapters, &toc, &images))
                .await
                .map_err(|e| AppError::Internal(format!("save: {e}")))?
                .map_err(AppError::Internal)?;
            let row = match library::index_file(db, uid, &dest).await {
                Ok(r) => r,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&dest).await;
                    return Err(e);
                }
            };
            dl::record_download(db, uid, "arxiv", &paper.id, &row.id, &paper.html_url())?;
            crate::store::touch(db, uid, &row.id)?;
            let row = crate::store::get(db, uid, &row.id)?.unwrap_or(row);
            return Ok((row, false));
        }
    }
    // No HTML version (or the PDF asked for): the PDF.
    stage("pdf");
    let pu = url::Url::parse(&paper.pdf_url()).map_err(|e| AppError::Internal(e.to_string()))?;
    let part = dir.join(format!(".reader-download-{}.part", uuid::Uuid::new_v4()));
    limiter().acquire().await;
    let got = net::download_to(&pu, &net::Access::default(), &part, net::MAX_BOOK, progress).await.map_err(bad)?;
    if !is_arxiv_host(&got.final_url) || super::sniff_ok(&part, "pdf").is_err() {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(AppError::BadRequest("arXiv did not send a PDF".into()));
    }
    let name = super::download_name(&format!("{} (arXiv {})", paper.title, paper.id.replace('/', "-")), &paper.authors, "pdf");
    let dest = paths::unique_in(&dir, &name);
    if let Err(e) = tokio::fs::rename(&part, &dest).await {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(AppError::Internal(format!("cannot save the paper: {e}")));
    }
    let row = library::index_file(db, uid, &dest).await?;
    dl::record_download(db, uid, "arxiv-pdf", &paper.id, &row.id, &paper.pdf_url())?;
    if !pdf_only {
        dl::record_download(db, uid, "arxiv", &paper.id, &row.id, &paper.pdf_url())?;
        stage("reflow");
        // Reflow failing (a scanned paper) still leaves the PDF in the library.
        let _ = crate::reflow::convert_async(dest.clone(), progress).await;
        library::refresh_file(db, uid, &dest).await?;
    }
    crate::store::set_meta(db, uid, &row.id, &paper.title, &paper.authors, &format!("arXiv:{}{}", paper.id, paper.version))?;
    crate::store::touch(db, uid, &row.id)?;
    let row = crate::store::get(db, uid, &row.id)?.unwrap_or(row);
    Ok((row, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &str = r#"<?xml version='1.0' encoding='UTF-8'?>
<feed xmlns:opensearch="http://a9.com/-/spec/opensearch/1.1/" xmlns:arxiv="http://arxiv.org/schemas/atom" xmlns="http://www.w3.org/2005/Atom">
  <opensearch:totalResults>12465</opensearch:totalResults>
  <entry>
    <id>http://arxiv.org/abs/2612.06311v1</id>
    <title>Sphere Encoders for One-Step
      Text-to-Image Generation</title>
    <updated>2026-12-03T18:59:22Z</updated>
    <link href="https://arxiv.org/abs/2612.06311v1" rel="alternate" type="text/html"/>
    <summary>One-step generators with $\alpha$ &amp; more.</summary>
    <category term="cs.CV" scheme="http://arxiv.org/schemas/atom"/>
    <category term="cs.LG" scheme="http://arxiv.org/schemas/atom"/>
    <published>2026-12-03T18:59:22Z</published>
    <arxiv:comment>Project Page</arxiv:comment>
    <arxiv:primary_category term="cs.CV"/>
    <arxiv:doi>10.1000/xyz</arxiv:doi>
    <author><name>Ruchit Rawal</name></author>
    <author><name>Tom Goldstein</name></author>
  </entry>
  <entry>
    <id>http://arxiv.org/abs/hep-th/9711200v3</id>
    <title>The Large N Limit of Superconformal Field Theories and Supergravity</title>
    <summary>We show that the large N limit...</summary>
    <published>1997-11-27T00:00:00Z</published>
    <updated>1998-01-22T00:00:00Z</updated>
    <category term="hep-th"/>
    <author><name>Juan M. Maldacena</name></author>
  </entry>
</feed>"#;

    #[test]
    fn atom_is_parsed() {
        let (papers, total) = parse_atom(FEED).unwrap();
        assert_eq!(total, 12465);
        assert_eq!(papers.len(), 2);
        let p = &papers[0];
        assert_eq!((p.id.as_str(), p.version.as_str()), ("2612.06311", "v1"));
        assert_eq!(p.title, "Sphere Encoders for One-Step Text-to-Image Generation");
        assert_eq!(p.authors, vec!["Ruchit Rawal", "Tom Goldstein"]);
        assert_eq!(p.summary, "One-step generators with $\\alpha$ & more.");
        assert_eq!((p.published.as_str(), p.primary.as_str(), p.doi.as_str()), ("2026-12-03", "cs.CV", "10.1000/xyz"));
        assert_eq!(p.categories, vec!["cs.CV", "cs.LG"]);
        let old = &papers[1];
        assert_eq!((old.id.as_str(), old.version.as_str(), old.primary.as_str()), ("hep-th/9711200", "v3", "hep-th"));
        assert_eq!(old.pdf_url(), "https://arxiv.org/pdf/hep-th/9711200v3");
        let item = p.item();
        assert_eq!(item.id, "arxiv:2612.06311");
        assert_eq!(item.source_ref(), "2612.06311");
        let err = r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><id>http://arxiv.org/api/errors#incorrect_id_format</id><summary>incorrect id format for 12</summary></entry></feed>"#;
        assert!(parse_atom(err).unwrap_err().contains("incorrect id format"));
    }

    #[test]
    fn ids_are_recognised() {
        let p = |s: &str| parse_id(s);
        assert_eq!(p("2612.06311"), Some(("2612.06311".into(), None)));
        assert_eq!(p("arXiv:2612.06311v2"), Some(("2612.06311".into(), Some("v2".into()))));
        assert_eq!(p("https://arxiv.org/abs/2612.06311v2"), Some(("2612.06311".into(), Some("v2".into()))));
        assert_eq!(p("https://arxiv.org/pdf/2612.06311.pdf"), Some(("2612.06311".into(), None)));
        assert_eq!(p("arxiv.org/html/2401.00001v1"), Some(("2401.00001".into(), Some("v1".into()))));
        assert_eq!(p("hep-th/9711200v3"), Some(("hep-th/9711200".into(), Some("v3".into()))));
        assert_eq!(p("math.GT/0309136"), Some(("math.GT/0309136".into(), None)));
        assert_eq!(p("https://evil.org/abs/2612.06311"), None);
        assert_eq!(p("12345"), None);
        assert_eq!(p("../../etc/passwd"), None);
    }

    #[test]
    fn queries_are_built() {
        assert_eq!(search_query("diffusion models", "all", "", "").unwrap(), "(all:diffusion AND all:models)");
        assert_eq!(search_query("\"diffusion models\"", "ti", "", "cs.LG").unwrap(), "ti:\"diffusion models\" AND cat:cs.LG");
        assert_eq!(search_query("", "all", "Tom Goldstein", "math").unwrap(), "au:\"Tom Goldstein\" AND cat:math*");
        assert_eq!(search_query("x) OR (y", "all", "", "").unwrap(), "(all:x AND all:OR AND all:y)");
        assert!(search_query("", "all", "", "").is_none());
        assert!(category_term("cs.AI; DROP").is_none());
        let u = api_url("all:x AND cat:cs.LG", "latest", 20, 20);
        assert!(u.starts_with("https://export.arxiv.org/api/query?search_query=all%3Ax+AND+cat%3Acs.LG&sortBy=submittedDate&sortOrder=descending&start=20&max_results=20"), "{u}");
    }

    #[test]
    fn bibtex_from_metadata() {
        let (papers, _) = parse_atom(FEED).unwrap();
        let b = bibtex(&papers[0]);
        assert!(b.starts_with("@misc{rawal2026sphere,"), "{b}");
        assert!(b.contains("author={Ruchit Rawal and Tom Goldstein}"));
        assert!(b.contains("eprint={2612.06311}") && b.contains("primaryClass={cs.CV}") && b.contains("doi={10.1000/xyz}"));
        assert!(b.ends_with("url={https://arxiv.org/abs/2612.06311},\n}"));
        let mut p = papers[1].clone();
        p.title = "The 100% & #1 result".into();
        let b = bibtex(&p);
        assert!(b.contains("title={The 100\\% \\& \\#1 result}"), "{b}");
        assert!(b.starts_with("@misc{maldacena1997100,"), "{b}");
    }

    #[tokio::test]
    async fn rate_limiter_spaces_requests() {
        let l = RateLimiter::new(Duration::from_millis(120));
        let t = Instant::now();
        l.acquire().await;
        assert!(t.elapsed() < Duration::from_millis(60));
        l.acquire().await;
        l.acquire().await;
        assert!(t.elapsed() >= Duration::from_millis(240), "{:?}", t.elapsed());
        // Concurrent callers queue one after another.
        let l = std::sync::Arc::new(RateLimiter::new(Duration::from_millis(80)));
        let t = Instant::now();
        let hs: Vec<_> = (0..3).map(|_| { let l = l.clone(); tokio::spawn(async move { l.acquire().await; Instant::now() }) }).collect();
        let mut times = Vec::new();
        for h in hs {
            times.push(h.await.unwrap().duration_since(t));
        }
        times.sort();
        assert!(times[2] >= Duration::from_millis(160), "{times:?}");
    }

    #[test]
    fn non_arxiv_hosts_refused() {
        assert!(is_arxiv_host(&url::Url::parse("https://arxiv.org/html/1").unwrap()));
        assert!(is_arxiv_host(&url::Url::parse("https://export.arxiv.org/api/query").unwrap()));
        assert!(!is_arxiv_host(&url::Url::parse("https://arxiv.org.evil.com/").unwrap()));
        assert!(!is_arxiv_host(&url::Url::parse("https://static.arxiv.org/x.png").unwrap()));
    }

    /// Live checks (network, arXiv's rate limit applies):
    /// `cargo test -p shiny-reader-plugin -- --ignored live_arxiv`.
    #[tokio::test]
    #[ignore]
    async fn live_arxiv_search_and_html_paper() {
        let q = Query { source: "arxiv".into(), query: "diffusion models".into(), category: Some("cs.LG".into()), sort: "latest".into(), ..Default::default() };
        let db = crate::store::tests::test_db();
        let r = browse(&db, "u", &q).await.unwrap();
        assert!(!r.items.is_empty() && r.total.unwrap_or(0) > 100, "{:?}", r.total);
        assert!(r.items.iter().all(|i| i.id.starts_with("arxiv:") && !i.title.is_empty()));
        let p = fetch_paper("1706.03762").await.unwrap();
        assert_eq!(p.title, "Attention Is All You Need");
        let t = Instant::now();
        let (status, body, final_url, ct) = get(&url::Url::parse(&p.html_url()).unwrap(), "text/html", Duration::from_secs(60), MAX_PAGE).await.unwrap();
        assert!(t.elapsed() >= Duration::from_secs(2), "the limiter spaces requests");
        assert_eq!(status, 200);
        assert!(ct.contains("html"));
        let prep = super::super::arxiv_html::prepare(&String::from_utf8_lossy(&body), &final_url).unwrap();
        assert!(prep.chapters.len() >= 5, "{}", prep.chapters.len());
        assert!(prep.chapters.iter().any(|c| c.body.contains("<math")));
        assert!(!prep.figures.is_empty());
        let (st, img, _, ict) = get(&prep.figures[0].url, "image/*", Duration::from_secs(60), MAX_FIGURE).await.unwrap();
        assert_eq!(st, 200);
        assert!(ict.starts_with("image/") && !img.is_empty());
        let (st, _, _, _) = get(&url::Url::parse("https://arxiv.org/html/hep-th/9711200").unwrap(), "text/html", Duration::from_secs(60), MAX_PAGE).await.unwrap();
        assert_eq!(st, 404, "no HTML version for this old paper");
    }

    /// Live: save a paper with an HTML version and one without (its PDF,
    /// reflowed) into a home (`READER_LIVE_HOME`, else a temporary folder).
    #[tokio::test]
    #[ignore]
    async fn live_arxiv_save_html_and_pdf() {
        let tmp = tempfile::tempdir().unwrap();
        let home = std::env::var("READER_LIVE_HOME").map(std::path::PathBuf::from).unwrap_or_else(|_| tmp.path().to_path_buf());
        std::env::set_var("SHINY_READER_REFLOW_DIR", home.join(".reflow-cache"));
        let db = crate::store::tests::test_db();
        let stages = std::sync::Mutex::new(Vec::new());
        let (row, already) = save(&db, "u", &home, "1706.03762", false, &|s| stages.lock().unwrap().push(s.to_string()), &|_, _| {}).await.unwrap();
        assert!(!already);
        assert_eq!(row.format, "epub");
        assert!(row.path.contains("/Books/Papers/"), "{}", row.path);
        assert!(row.is_paper());
        let l = crate::book::load(std::path::Path::new(&row.path)).unwrap();
        assert!(l.book.chapters.len() >= 5);
        assert!((0..l.book.chapters.len()).any(|i| l.book.chapter_html(i, "B").unwrap().contains("<math")));
        assert!(stages.lock().unwrap().contains(&"figures".to_string()));
        let (again, already) = save(&db, "u", &home, "arxiv:1706.03762", false, &|_| {}, &|_, _| {}).await.unwrap();
        assert!(already && again.id == row.id);
        let (pdf, _) = save(&db, "u", &home, "hep-th/9711200", false, &|_| {}, &|_, _| {}).await.unwrap();
        assert_eq!(pdf.format, "pdf");
        assert!(pdf.title.contains("Large N"), "{}", pdf.title);
        let l = crate::book::load(std::path::Path::new(&pdf.path)).unwrap();
        assert!(l.book.is_reflowed(), "the PDF was reflowed");
        assert!(l.book.chapters.len() >= 2);
    }
}
