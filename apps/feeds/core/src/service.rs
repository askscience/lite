//! Operations shared by the routes and the agent tools that touch the
//! network: subscribing, refreshing (and the background refresher),
//! full-text extraction, OPML import and episode downloads.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{json, Value as Json};
use lite_compat::db::Db;
use lite_compat::errors::AppError;
use tokio::sync::Notify;

use crate::discover;
use crate::extract;
use crate::fetch::{self, FeedFetch, Found};
use crate::store::{self, Feed, NewFeed};

/* ── Subscribing ────────────────────────────────────────────── */

/// What subscribing to an address did.
pub enum Subscribed {
    /// Now subscribed (or already was).
    Feed { feed: Box<Feed>, existed: bool },
    /// The page advertises several feeds: the caller picks one.
    Choices(Vec<discover::Candidate>),
}

/// Subscribe to `raw` (a feed URL or a site's URL). With `pick_first`, a
/// page advertising several feeds subscribes to the first one.
pub async fn subscribe(db: &Db, uid: &str, raw: &str, folder: Option<&str>, title: Option<String>, pick_first: bool) -> Result<Subscribed, AppError> {
    let checked = fetch::check_url(raw).map_err(AppError::BadRequest)?;
    if let Some(existing) = store::feed_by_url(db, uid, checked.as_str()) {
        return Ok(Subscribed::Feed { feed: Box::new(existing), existed: true });
    }
    let folder_id = match folder {
        Some(name) => store::folder_named(db, uid, name)?.map(|f| f.id),
        None => None,
    };
    let found = fetch::discover(checked.as_str()).await.map_err(AppError::BadRequest)?;
    let (url, feed, etag, lm) = match found {
        Found::Feed { url, feed, etag, last_modified } => (url, feed, etag, last_modified),
        Found::Choices(list) if list.len() == 1 || pick_first => {
            let pick = list[0].url.clone();
            if let Some(existing) = store::feed_by_url(db, uid, &pick) {
                return Ok(Subscribed::Feed { feed: Box::new(existing), existed: true });
            }
            match fetch::fetch_feed(&pick, "", "").await {
                Ok(FeedFetch::Ok { feed, etag, last_modified, .. }) => (pick, feed, etag, last_modified),
                Ok(FeedFetch::NotModified) => return Err(AppError::BadRequest("the feed did not answer".into())),
                Err(e) => return Err(AppError::BadRequest(format!("could not read the feed: {}", e.message))),
            }
        }
        Found::Choices(list) => return Ok(Subscribed::Choices(list)),
    };
    if let Some(existing) = store::feed_by_url(db, uid, &url) {
        return Ok(Subscribed::Feed { feed: Box::new(existing), existed: true });
    }
    let f = store::insert_feed(db, uid, &NewFeed { url: &url, folder_id, title: title.filter(|t| !t.trim().is_empty()) }, &feed, &etag, &lm)?;
    wake();
    Ok(Subscribed::Feed { feed: Box::new(f), existed: false })
}

/// OPML import: subscribe to every feed not already there. Feeds are added
/// from the file's own titles and fetched by the background refresher, so a
/// large file imports at once. Returns (added, skipped).
pub fn import_opml(db: &Db, uid: &str, text: &str) -> Result<(usize, usize), AppError> {
    let list = discover::parse_opml(text).map_err(AppError::BadRequest)?;
    let (mut added, mut skipped) = (0, 0);
    for o in list {
        let Ok(u) = fetch::check_url(&o.url) else {
            skipped += 1;
            continue;
        };
        if store::feed_by_url(db, uid, u.as_str()).is_some() {
            skipped += 1;
            continue;
        }
        let folder_id = if o.folder.is_empty() { None } else { store::folder_named(db, uid, &o.folder)?.map(|f| f.id) };
        let placeholder = crate::parse::ParsedFeed { title: o.title.clone(), site_url: o.site_url.clone(), ..Default::default() };
        let f = store::insert_feed(db, uid, &NewFeed { url: u.as_str(), folder_id, title: None }, &placeholder, "", "")?;
        // Due now: the refresher fetches it on its next turn.
        store::make_due(db, uid, Some(&f.id))?;
        added += 1;
    }
    wake();
    Ok((added, skipped))
}

pub fn export_opml(db: &Db, uid: &str) -> Result<String, AppError> {
    let folders = store::folders(db, uid)?;
    let list: Vec<discover::OpmlFeed> = store::feeds(db, uid)?
        .into_iter()
        .map(|f| discover::OpmlFeed {
            title: f.display_title(),
            folder: f.folder_id.as_ref().and_then(|id| folders.iter().find(|x| &x.id == id)).map(|x| x.name.clone()).unwrap_or_default(),
            url: f.url,
            site_url: f.site_url,
        })
        .collect();
    Ok(discover::write_opml("Lite feeds", &list))
}

/* ── Refreshing ─────────────────────────────────────────────── */

/// How many feeds are fetched at once.
const PARALLEL: usize = 4;
/// New articles of a full-text feed extracted per refresh.
const EXTRACT_PER_FETCH: usize = 8;

fn notify() -> &'static Notify {
    static N: OnceLock<Notify> = OnceLock::new();
    N.get_or_init(Notify::new)
}

/// The article the window opened last, per user, so "summarise this
/// article" can name it: (item id, when). Kept in memory only.
fn opened() -> &'static std::sync::Mutex<std::collections::HashMap<String, (String, std::time::Instant)>> {
    static M: OnceLock<std::sync::Mutex<std::collections::HashMap<String, (String, std::time::Instant)>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

/// Remember that the window opened `item_id`.
pub fn note_opened(uid: &str, item_id: &str) {
    if let Ok(mut m) = opened().lock() {
        m.insert(uid.to_string(), (item_id.to_string(), std::time::Instant::now()));
    }
}

/// The article the window opened in the last few hours, if any.
pub fn last_opened(uid: &str) -> Option<String> {
    let m = opened().lock().ok()?;
    let (id, at) = m.get(uid)?;
    (at.elapsed() < Duration::from_secs(6 * 3600)).then(|| id.clone())
}

/// Re-plan now (a feed was added or made due).
pub fn wake() {
    notify().notify_one();
}

/// Fetch one feed and store the result. Returns the number of new items.
pub async fn refresh_feed(db: &Db, f: &Feed) -> Result<usize, String> {
    match fetch::fetch_feed(&f.url, &f.etag, &f.last_modified).await {
        Ok(FeedFetch::NotModified) => {
            let _ = store::record_not_modified(db, f);
            Ok(0)
        }
        Ok(FeedFetch::Ok { feed, etag, last_modified, .. }) => {
            let fresh = store::record_fetch(db, f, &feed, &etag, &last_modified).map_err(|e| e.to_string())?;
            if f.full_text && !fresh.is_empty() {
                for (id, url) in store::needing_extraction(db, &f.id, &fresh).into_iter().take(EXTRACT_PER_FETCH) {
                    let _ = extract_into(db, &f.user_id, &id, &f.url, &url).await;
                }
            }
            Ok(fresh.len())
        }
        Err(e) => {
            let _ = store::record_error(db, f, &e.message, e.retry_after);
            Err(e.message)
        }
    }
}

/// Refresh now: one feed, or every feed of the user. Returns (feeds, new
/// items, errors).
pub async fn refresh_now(db: &Db, uid: &str, feed_id: Option<&str>) -> Result<Json, AppError> {
    let list: Vec<Feed> = match feed_id {
        Some(id) => vec![store::feed(db, uid, id)?],
        None => store::feeds(db, uid)?,
    };
    let results = run_parallel(db, list.clone()).await;
    let new_items: usize = results.iter().filter_map(|r| r.as_ref().ok()).sum();
    let errors: Vec<Json> = list
        .iter()
        .zip(results.iter())
        .filter_map(|(f, r)| r.as_ref().err().map(|e| json!({ "feed_id": f.id, "title": f.display_title(), "error": e })))
        .collect();
    Ok(json!({ "feeds": list.len(), "new_items": new_items, "errors": errors }))
}

async fn run_parallel(db: &Db, list: Vec<Feed>) -> Vec<Result<usize, String>> {
    use futures::StreamExt;
    futures::stream::iter(list.into_iter().map(|f| async move { refresh_feed(db, &f).await }))
        .buffered(PARALLEL)
        .collect()
        .await
}





/* ── Full text ──────────────────────────────────────────────── */

async fn extract_into(db: &Db, uid: &str, id: &str, feed: &str, url: &str) -> Result<(), String> {
    let (page, _final, ct) = fetch::fetch_page(feed, url).await?;
    if !ct.is_empty() && !ct.contains("html") {
        return Err("the article is not a web page".into());
    }
    let (content, _title) = tokio::task::spawn_blocking(move || extract::extract(&page))
        .await
        .map_err(|e| e.to_string())?
        .ok_or("could not find the article text on the page")?;
    store::set_full_content(db, uid, id, &content).map_err(|e| e.to_string())
}

/// Fetch the article page and keep its main text (the "full text" view).
pub async fn extract_item(db: &Db, uid: &str, id: &str) -> Result<store::Item, AppError> {
    let it = store::item(db, uid, id)?;
    if it.url.is_empty() {
        return Err(AppError::BadRequest("this item has no web page".into()));
    }
    let feed = store::feed(db, uid, &it.feed_id).map(|f| f.url).unwrap_or_default();
    extract_into(db, uid, id, &feed, &it.url).await.map_err(AppError::BadRequest)?;
    store::item(db, uid, id)
}

/* ── Downloads ──────────────────────────────────────────────── */

fn process_home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

/// The user's home: the real Linux home when the account is bound to one,
/// otherwise the account's virtual home (the Files plugin's rule).
pub fn home_for(uid: &str, os_home: Option<&str>) -> PathBuf {
    match os_home.map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => PathBuf::from(h),
        None => process_home().join(".shiny").join("home").join(lite_compat::util::sanitize_user(uid)),
    }
}

/// A file-system-safe name.
pub fn safe_name(s: &str, max: usize) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '(' | ')') { c } else { ' ' })
        .collect();
    let joined = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed: String = joined.trim_matches('.').chars().take(max).collect();
    if trimmed.trim().is_empty() {
        "episode".into()
    } else {
        trimmed.trim().to_string()
    }
}

fn extension_for(url: &str, mime: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    for e in ["mp3", "m4a", "aac", "ogg", "oga", "opus", "flac", "wav", "mp4", "m4v", "webm", "mov"] {
        if path.ends_with(&format!(".{e}")) {
            return e;
        }
    }
    match mime {
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        _ => "mp3",
    }
}

/// Where an episode is saved: `~/Podcasts/<podcast>/<date> <title>.<ext>`.
pub fn episode_path(home: &Path, it: &store::Item) -> PathBuf {
    let date = it.published_at.as_deref().unwrap_or(&it.sort_at).get(..10).unwrap_or("").to_string();
    let name = format!("{} {}", date, safe_name(&it.title, 90));
    home.join("Podcasts")
        .join(safe_name(&it.feed_title, 60))
        .join(format!("{}.{}", name.trim(), extension_for(&it.enclosure_url, &it.enclosure_type)))
}

fn downloading() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static S: OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Queues the download of item `id`'s episode into `~/Podcasts` (LiteAura's
/// `start_download` without the spawn): the caller runs [`run_download`] on a
/// thread of its own. Returns the item and the file to write, or None as the
/// path when the episode is on disk already.
pub fn queue_download(db: &Db, uid: &str, id: &str, os_home: Option<&str>) -> Result<(store::Item, Option<PathBuf>), AppError> {
    let it = store::item(db, uid, id)?;
    if !it.is_media() {
        return Err(AppError::BadRequest("this item has no episode to download".into()));
    }
    if it.download_state == "done" && Path::new(&it.download_path).is_file() {
        return Ok((it, None));
    }
    let path = episode_path(&home_for(uid, os_home), &it);
    store::set_download(db, id, "queued", 0.0, Some(&path.to_string_lossy()))?;
    Ok((store::item(db, uid, id)?, Some(path)))
}

/// Downloads item `id`'s episode to `path` (LiteAura's `spawn_download` task):
/// once per item at a time, the state ends `done` or `error`, or the file goes
/// when the download was cancelled meanwhile. False when it did not finish.
pub async fn run_download(db: &Db, uid: &str, id: &str, path: &Path) -> bool {
    if !downloading().lock().map(|mut s| s.insert(id.to_string())).unwrap_or(false) {
        return false;
    }
    let result = download(db, uid, id, path).await;
    if let Ok(mut s) = downloading().lock() {
        s.remove(id);
    }
    // The user may have cancelled meanwhile (state back to '').
    let still_wanted = store::item(db, uid, id).map(|i| !i.download_state.is_empty()).unwrap_or(false);
    match result {
        Ok(()) if still_wanted => store::set_download(db, id, "done", 1.0, None).is_ok(),
        Ok(()) => {
            let _ = tokio::fs::remove_file(path).await;
            false
        }
        Err(e) => {
            eprintln!("feeds: download failed: {e}");
            let _ = tokio::fs::remove_file(part_path(path)).await;
            if still_wanted {
                let _ = store::set_download(db, id, "error", 0.0, None);
            }
            false
        }
    }
}





fn part_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".part");
    PathBuf::from(p)
}

async fn download(db: &Db, uid: &str, id: &str, path: &Path) -> Result<(), String> {
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;
    let it = store::item(db, uid, id).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await.map_err(|e| e.to_string())?;
    }
    store::set_download(db, id, "downloading", 0.0, None).map_err(|e| e.to_string())?;
    // Episodes are large: no overall timeout, only a stall timeout per chunk.
    let feed = store::feed(db, uid, &it.feed_id).map(|f| f.url).unwrap_or_default();
    let resp = fetch::get(&feed, &it.enclosure_url).await?.timeout(Duration::from_secs(7 * 86400)).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("the server answered {}", resp.status()));
    }
    let total = resp.content_length().unwrap_or(it.enclosure_length.max(0) as u64);
    let part = part_path(path);
    let mut file = tokio::fs::File::create(&part).await.map_err(|e| e.to_string())?;
    let mut stream = resp.bytes_stream();
    let mut done: u64 = 0;
    let mut last_report = std::time::Instant::now();
    loop {
        let next = tokio::time::timeout(Duration::from_secs(60), stream.next()).await.map_err(|_| "the download stalled".to_string())?;
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|e| e.to_string())?;
        file.write_all(&chunk).await.map_err(|e| e.to_string())?;
        done += chunk.len() as u64;
        if last_report.elapsed() > Duration::from_millis(800) {
            last_report = std::time::Instant::now();
            // Cancelled from the window or a tool?
            if store::item(db, uid, id).map(|i| i.download_state.is_empty()).unwrap_or(true) {
                drop(file);
                let _ = tokio::fs::remove_file(&part).await;
                return Ok(());
            }
            let p = if total > 0 { (done as f64 / total as f64).min(0.99) } else { 0.0 };
            let _ = store::set_download(db, id, "downloading", p, None);
        }
    }
    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);
    tokio::fs::rename(&part, path).await.map_err(|e| e.to_string())?;
    Ok(())
}

/// Remove a download (or cancel one in progress).
pub async fn delete_download(db: &Db, uid: &str, id: &str) -> Result<store::Item, AppError> {
    let it = store::item(db, uid, id)?;
    store::set_download(db, id, "", 0.0, Some(""))?;
    if !it.download_path.is_empty() {
        let p = PathBuf::from(&it.download_path);
        let _ = tokio::fs::remove_file(&p).await;
        let _ = tokio::fs::remove_file(part_path(&p)).await;
    }
    store::item(db, uid, id)
}



#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode_paths_are_safe() {
        let it = store::Item {
            title: "Ep. 5: ../../etc/passwd?".into(),
            feed_title: "My/Show".into(),
            enclosure_url: "https://cdn.ex/a.m4a?x=1".into(),
            published_at: Some("2026-12-01T10:00:00.000Z".into()),
            ..Default::default()
        };
        let p = episode_path(Path::new("/home/u"), &it);
        assert_eq!(p, PathBuf::from("/home/u/Podcasts/My Show/2026-12-01 Ep. 5 .. .. etc passwd.m4a"));
        assert!(p.starts_with("/home/u/Podcasts"));
    }

    #[test]
    fn opml_import_adds_feeds_and_folders() {
        let (db, path) = store::tests::test_db(true);
        let text = r#"<opml version="2.0"><body><outline text="Tech"><outline text="A" xmlUrl="https://a.ex/rss"/></outline>
            <outline text="B" xmlUrl="https://b.ex/rss"/><outline text="Bad" xmlUrl="ftp://x"/></body></opml>"#;
        assert_eq!(import_opml(&db, "u1", text).unwrap(), (2, 1));
        assert_eq!(import_opml(&db, "u1", text).unwrap(), (0, 3));
        let feeds = store::feeds(&db, "u1").unwrap();
        assert_eq!(feeds.len(), 2);
        let out = export_opml(&db, "u1").unwrap();
        let back = discover::parse_opml(&out).unwrap();
        assert!(back.iter().any(|f| f.title == "A" && f.folder == "Tech"));
        let _ = std::fs::remove_file(path);
    }
}
