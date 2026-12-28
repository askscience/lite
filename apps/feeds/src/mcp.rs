//! `lite-feeds --mcp`: the Feeds tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Ported from LiteAura's feeds agent tools
//! (`plugins/feeds/src/tools`): same names, parameters and results, on the
//! window's database (`~/.local/share/lite/feeds/feeds.db`). After a change
//! the window and the widgets read it again.
//!
//! `podcasts_play` plays an audio episode (the downloaded file, else its
//! address) in Lite's music player (`lite-music --player`), a video or an
//! episode without Music in the system's player; `podcasts_control` drives
//! the music player and keeps the speed setting.

use std::cell::OnceCell;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use lite_compat::{AppError, Db};
use lite_feeds_core::service::{self, Subscribed};
use lite_feeds_core::store::{self, FeedPatch, ItemQuery, Mark, SettingsPatch};
use lite_feeds_core::{html, parse, suggest, MIGRATIONS};
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_ui::pinned;
use serde_json::{json, Value};

use crate::{APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// The database and a runtime for the network calls, made on first use (so
/// `initialize` answers at once).
struct Ctx {
    db: OnceCell<Db>,
    rt: OnceCell<tokio::runtime::Runtime>,
}

impl Ctx {
    fn db(&self) -> Result<&Db, ToolError> {
        if let Some(db) = self.db.get() {
            return Ok(db);
        }
        let path = lite_core::paths::data_dir("feeds").join("feeds.db");
        let db = Db::open_file(&path).map_err(|e| ToolError::new(format!("{}: {e}", path.display())))?;
        if let Err(e) = db.migrate(MIGRATIONS) {
            eprintln!("{APP}: migrations: {e}");
        }
        Ok(self.db.get_or_init(|| db))
    }

    fn block_on<F: std::future::Future>(&self, f: F) -> Result<F::Output, ToolError> {
        if self.rt.get().is_none() {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| ToolError::new(e.to_string()))?;
            let _ = self.rt.set(rt);
        }
        Ok(self.rt.get().expect("runtime").block_on(f))
    }
}

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Feeds");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// After a change: the window and its widgets read their data again.
fn changed() {
    lite_core::bus::send(APP, "refresh");
    crate::notify_widgets();
}

fn err(e: AppError) -> ToolError {
    ToolError::new(e.to_string())
}

type Run = fn(&Ctx, &Value) -> Result<Value, ToolError>;

fn pins(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let folders: Vec<(String, String)> = store::folders(db, USER)?.into_iter().map(|f| (f.id, f.name)).collect();
    let feeds: Vec<_> = store::feeds(db, USER)?.into_iter().map(|f| (f.id.clone(), f.display_title(), f.kind == "podcast")).collect();
    let groups = crate::model::tag_groups(&folders, feeds.iter().map(|f| (f.0.as_str(), f.1.as_str(), f.2)));
    pinned::tool(APP, p, &groups, true).map_err(ToolError::new)
}

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx { db: OnceCell::new(), rt: OnceCell::new() });
    let tool = |name: &str, run: Run| {
        let c = ctx.clone();
        Tool::new(name, move |a| run(&c, a))
    };
    let feed = json!({ "type": "string", "description": "feed_id, title or url." });
    let item = json!({ "type": "string", "description": "An item_id from feeds_items." });
    let filter = json!({ "type": "string", "enum": ["unread", "all", "starred", "podcasts", "queue", "downloads"] });
    vec![
        tool("feeds_list", list)
            .title("List feeds")
            .description("The subscriptions (news feeds and podcasts) with unread counts and folders, plus totals.")
            .aliases(&["list_feeds", "feeds_subscriptions", "my_feeds", "podcasts_list"])
            .read_only(),
        tool("feeds_subscribe", subscribe)
            .title("Subscribe")
            .description("Subscribe to a news feed or podcast; url may be a website (its feed is found). Several feeds on a site return choices: call again with one url.")
            .aliases(&["feeds_add", "subscribe_feed", "add_feed", "podcasts_subscribe", "add_podcast"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string" },
                    "folder": { "type": "string", "description": "Created if new." },
                    "title": { "type": "string" }
                },
                "required": ["url"]
            }))
            .open_world(),
        tool("feeds_unsubscribe", unsubscribe)
            .title("Unsubscribe")
            .description("Remove a subscription and its items; its downloaded episodes are deleted.")
            .aliases(&["feeds_remove", "unsubscribe_feed", "remove_feed", "podcasts_unsubscribe"])
            .schema(json!({ "type": "object", "properties": { "feed": feed }, "required": ["feed"] }))
            .destructive(),
        tool("feeds_update", update)
            .title("Change feed")
            .description("Change one subscription: only the fields given.")
            .aliases(&["feeds_edit", "feeds_move", "feeds_notify", "feed_settings"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "feed": feed,
                    "title": { "type": "string" },
                    "folder": { "type": "string", "description": "\"\" = no folder; created if new." },
                    "full_text": { "type": "boolean", "description": "Download the full article for truncated feeds." },
                    "keep_days": { "type": "integer", "minimum": 0 },
                    "keep_items": { "type": "integer", "minimum": 0, "description": "0 = default." }
                },
                "required": ["feed"]
            }))
            .idempotent(),
        tool("feeds_folders", folders)
            .title("Folders")
            .description("List, create, rename or delete folders; a deleted folder's feeds move to the top level.")
            .aliases(&["feeds_folder", "feeds_categories"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["list", "create", "rename", "delete"], "default": "list" },
                    "name": { "type": "string" },
                    "new_name": { "type": "string" }
                }
            })),
        tool("feeds_items", items)
            .title("List items")
            .description("Articles and episodes, newest first, with item_id, feed, excerpt and episode state.")
            .aliases(&["feeds_unread", "feeds_search", "feeds_news", "news_list", "podcasts_episodes"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "filter": filter,
                    "feed": feed,
                    "folder": { "type": "string" },
                    "query": { "type": "string", "description": "Full-text search." },
                    "since_hours": { "type": "number" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                }
            }))
            .read_only(),
        tool("feeds_read", read)
            .title("Read article")
            .description("The text of one article, to summarise or answer about it; marks it read. Without item_id: the article open in the Feeds window.")
            .aliases(&["feeds_article", "read_article", "feeds_open"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "item_id": item,
                    "full": { "type": "boolean", "description": "Fetch the full article from its web page (automatic for short items)." },
                    "max_chars": { "type": "integer", "minimum": 500, "maximum": 60000, "default": 12000 },
                    "mark_read": { "type": "boolean", "default": true }
                }
            }))
            .open_world(),
        tool("feeds_mark", mark)
            .title("Mark items")
            .description("Mark items read, starred or played; or everything read with all: true (optionally one feed, folder or older items).")
            .aliases(&["feeds_mark_read", "feeds_star", "feeds_mark_all_read", "podcasts_mark_played"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "item_ids": { "type": "array", "items": { "type": "string" } },
                    "read": { "type": "boolean" },
                    "starred": { "type": "boolean" },
                    "played": { "type": "boolean" },
                    "all": { "type": "boolean" },
                    "feed": feed,
                    "folder": { "type": "string" },
                    "older_than_hours": { "type": "number" }
                }
            }))
            .idempotent(),
        tool("feeds_refresh", refresh)
            .title("Refresh feeds")
            .description("Check feeds for new items now (they also refresh by themselves).")
            .aliases(&["feeds_update_all", "refresh_feeds", "feeds_sync"])
            .schema(json!({ "type": "object", "properties": { "feed": feed } }))
            .open_world(),
        tool("feeds_suggest", suggestions)
            .title("Suggest feeds")
            .description("Starter news sources and podcasts for a language; nothing is subscribed.")
            .aliases(&["feeds_suggestions", "suggest_feeds"])
            .schema(json!({ "type": "object", "properties": { "lang": { "type": "string", "description": "e.g. \"it\"; default the system language." } } }))
            .read_only(),
        tool("feeds_opml", opml)
            .title("OPML import/export")
            .description("Import subscriptions from an OPML file or export them to one, inside the user's home.")
            .aliases(&["feeds_import", "feeds_export", "opml"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["import", "export"], "default": "export" },
                    "path": { "type": "string", "description": "Home-relative; default feeds.opml." }
                }
            })),
        tool("feeds_pins", pins).title("Pinned tags").description(pinned::TOOL_ABOUT).schema(pinned::tool_schema()),
        tool("feeds_settings", settings)
            .title("Feeds settings")
            .description("Read or change settings; no params reads them.")
            .aliases(&["feeds_preferences"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "refresh_minutes": { "type": "integer", "minimum": 15, "maximum": 1440 },
                    "keep_days": { "type": "integer", "minimum": 1 },
                    "keep_items": { "type": "integer", "minimum": 10, "description": "Per feed." },
                    "speed": { "type": "number", "minimum": 0.5, "maximum": 3 },
                    "mark_on_scroll": { "type": "boolean" },
                    "proxy_images": { "type": "boolean", "description": "Show pictures in articles." }
                }
            }))
            .idempotent(),
        tool("podcasts_play", play)
            .title("Play episode")
            .description("Open an episode in the system's media player (the download when there is one). No params: the first of the queue.")
            .aliases(&["podcast_play", "play_podcast", "play_episode", "feeds_play"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "item_id": item,
                    "podcast": { "type": "string", "description": "Plays its newest unplayed episode." },
                    "query": { "type": "string" },
                    "from_start": { "type": "boolean" }
                }
            })),
        tool("podcasts_control", control)
            .title("Playback control")
            .description("Pause, resume, stop, seek (value: seconds) or skip (value: +/- seconds) the episode playing in Music's player; speed is kept as a setting.")
            .aliases(&["podcast_pause", "podcasts_pause", "podcasts_resume", "podcasts_speed", "podcasts_stop"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["pause", "resume", "stop", "next", "seek", "skip", "speed"] },
                    "value": { "type": "number" }
                }
            })),
        tool("podcasts_queue", queue)
            .title("Up next")
            .description("The listening queue: list, add, next (puts it first), remove, move (to index) or clear.")
            .aliases(&["podcast_queue", "queue_episode", "up_next"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["list", "add", "next", "remove", "move", "clear"], "default": "list" },
                    "item_id": item,
                    "index": { "type": "integer", "minimum": 0 }
                }
            })),
        tool("podcasts_download", download)
            .title("Download episode")
            .description("Download an episode to ~/Podcasts/<podcast>/ in the background, or delete the download with delete: true.")
            .aliases(&["podcast_download", "download_episode"])
            .schema(json!({
                "type": "object",
                "properties": { "item_id": item, "delete": { "type": "boolean" } },
                "required": ["item_id"]
            }))
            .open_world(),
    ]
}

fn first_str(p: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| p.param_str(k)).filter(|s| !s.trim().is_empty())
}

fn ids_param(p: &Value) -> Vec<String> {
    match p.get("item_ids").or_else(|| p.get("ids")) {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        Some(Value::String(s)) => s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
        _ => first_str(p, &["item_id", "id"]).into_iter().collect(),
    }
}

fn feed_brief(f: &store::Feed, unread: i64) -> Value {
    json!({
        "feed_id": f.id,
        "title": f.display_title(),
        "url": f.url,
        "site_url": f.site_url,
        "kind": f.kind,
        "unread": unread,
        "full_text": f.full_text,
        "error": if f.error.is_empty() { Value::Null } else { json!(f.error) },
    })
}

fn item_brief(i: &store::Item) -> Value {
    let mut v = json!({
        "item_id": i.id,
        "feed": i.feed_title,
        "title": i.title,
        "url": i.url,
        "published": i.published_at.as_deref().unwrap_or(&i.sort_at),
        "excerpt": i.excerpt(280),
        "read": i.read,
        "starred": i.starred,
    });
    if i.is_media() {
        v["episode"] = json!({
            "duration_s": i.duration,
            "position_s": i.position.round(),
            "played": i.played,
            "downloaded": i.download_state == "done",
            "queued": i.queue_pos.is_some(),
        });
    }
    v
}

fn unread_of(db: &Db, id: &str) -> Result<i64, ToolError> {
    Ok(store::feed_counts(db, USER).map_err(err)?.get(id).map(|c| c.0).unwrap_or(0))
}

/// The article the window opened in the last six hours.
fn last_opened() -> Option<String> {
    let path = crate::opened_file();
    let age = std::fs::metadata(&path).ok()?.modified().ok()?.elapsed().unwrap_or_default();
    if age > Duration::from_secs(6 * 3600) {
        return None;
    }
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The item named by the call: `item_id`, or a title search, or the article
/// open in the window.
fn target_item(db: &Db, p: &Value) -> Result<store::Item, ToolError> {
    if let Some(id) = first_str(p, &["item_id", "id"]) {
        if let Ok(it) = store::item(db, USER, &id) {
            return Ok(it);
        }
    }
    let Some(q) = first_str(p, &["title", "query", "q", "item"]) else {
        return last_opened()
            .and_then(|id| store::item(db, USER, &id).ok())
            .ok_or_else(|| ToolError::new("item_id required (from feeds_items); no article is open in the Feeds window"));
    };
    store::items(db, USER, &ItemQuery { q: Some(q.clone()), limit: 1, ..Default::default() })
        .map_err(err)?
        .into_iter()
        .next()
        .ok_or_else(|| ToolError::new(format!("no article matches \"{q}\"")))
}

fn folder_id(db: &Db, name: &str) -> Result<Option<String>, ToolError> {
    Ok(store::folders(db, USER).map_err(err)?.into_iter().find(|f| f.name.eq_ignore_ascii_case(name) || f.id == name).map(|f| f.id))
}

fn feed_id(db: &Db, p: &Value) -> Result<Option<String>, ToolError> {
    match first_str(p, &["feed", "feed_id"]) {
        Some(k) => Ok(Some(store::resolve_feed(db, USER, &k).map_err(err)?.id)),
        None => Ok(None),
    }
}

fn hours_ago(h: f64) -> String {
    store::iso(chrono::Utc::now() - chrono::Duration::minutes((h * 60.0) as i64))
}

fn list(c: &Ctx, _: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let counts = store::feed_counts(db, USER).map_err(err)?;
    let folders = store::folders(db, USER).map_err(err)?;
    let feeds: Vec<Value> = store::feeds(db, USER)
        .map_err(err)?
        .iter()
        .map(|f| {
            let mut v = feed_brief(f, counts.get(&f.id).map(|c| c.0).unwrap_or(0));
            v["folder"] = json!(f.folder_id.as_ref().and_then(|id| folders.iter().find(|x| &x.id == id)).map(|x| x.name.clone()));
            v
        })
        .collect();
    let totals = store::view_counts(db, USER).map_err(err)?;
    Ok(json!({
        "feeds": feeds,
        "folders": folders.iter().map(|f| f.name.clone()).collect::<Vec<_>>(),
        "unread": totals["unread"],
        "starred": totals["starred"],
        "queue": totals["queue"],
    }))
}

fn subscribe(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let url = first_str(p, &["url", "feed", "site", "address"]).ok_or_else(|| ToolError::new("url required"))?;
    let folder = first_str(p, &["folder", "category"]);
    let db = c.db()?;
    let r = c.block_on(service::subscribe(db, USER, &url, folder.as_deref(), first_str(p, &["title", "name"]), false))?.map_err(err)?;
    match r {
        Subscribed::Feed { feed, existed } => {
            let mut v = feed_brief(&feed, unread_of(db, &feed.id)?);
            v["already_subscribed"] = json!(existed);
            changed();
            Ok(v)
        }
        Subscribed::Choices(list) => Ok(json!({
            "choices": list.iter().map(|c| json!({ "url": c.url, "title": c.title })).collect::<Vec<_>>(),
            "note": "The site offers several feeds: ask the user or pick one and call feeds_subscribe with its url.",
        })),
    }
}

fn unsubscribe(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let key = first_str(p, &["feed", "feed_id", "title", "url", "name"]).ok_or_else(|| ToolError::new("feed required"))?;
    let db = c.db()?;
    let f = store::resolve_feed(db, USER, &key).map_err(err)?;
    let files = store::delete_feed(db, USER, &f.id).map_err(err)?;
    for path in &files {
        let _ = std::fs::remove_file(path);
    }
    changed();
    Ok(json!({ "feed_id": f.id, "title": f.display_title(), "removed_downloads": files.len() }))
}

fn update(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let key = first_str(p, &["feed", "feed_id", "url"]).ok_or_else(|| ToolError::new("feed required"))?;
    let db = c.db()?;
    let f = store::resolve_feed(db, USER, &key).map_err(err)?;
    let folder_id = match p.get("folder").and_then(|v| v.as_str()) {
        Some(name) if name.trim().is_empty() => Some(None),
        Some(name) => Some(store::folder_named(db, USER, name).map_err(err)?.map(|x| x.id)),
        None => None,
    };
    let patch = FeedPatch {
        title: p.param_str("title"),
        folder_id,
        notify: p.param_bool("notify"),
        full_text: p.param_bool("full_text"),
        keep_days: p.param_f64("keep_days").map(|x| x as i64),
        keep_items: p.param_f64("keep_items").map(|x| x as i64),
        url: None,
    };
    let f = store::update_feed(db, USER, &f.id, &patch).map_err(err)?;
    changed();
    Ok(feed_brief(&f, unread_of(db, &f.id)?))
}

fn folders(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let op = p.param_str("op").unwrap_or_else(|| "list".into());
    let find = |name: &str| -> Result<store::Folder, ToolError> {
        store::folders(db, USER)
            .map_err(err)?
            .into_iter()
            .find(|f| f.id == name || f.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| ToolError::new(format!("no folder \"{name}\"")))
    };
    let name = first_str(p, &["name", "folder"]);
    match op.as_str() {
        "create" => {
            store::folder_named(db, USER, name.as_deref().unwrap_or("")).map_err(err)?.ok_or_else(|| ToolError::new("name required"))?;
        }
        "rename" => {
            let f = find(name.as_deref().unwrap_or(""))?;
            let new_name = first_str(p, &["new_name", "to"]).ok_or_else(|| ToolError::new("new_name required"))?;
            store::rename_folder(db, USER, &f.id, &new_name).map_err(err)?;
        }
        "delete" => {
            let f = find(name.as_deref().unwrap_or(""))?;
            store::delete_folder(db, USER, &f.id).map_err(err)?;
        }
        "list" => {}
        other => return Err(ToolError::new(format!("unknown op '{other}'"))),
    }
    if op != "list" {
        changed();
    }
    let folders: Vec<String> = store::folders(db, USER).map_err(err)?.into_iter().map(|f| f.name).collect();
    Ok(json!({ "op": op, "folders": folders }))
}

fn items(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let query = first_str(p, &["query", "q", "search"]);
    let mut view = first_str(p, &["filter", "view"]).unwrap_or_else(|| if query.is_some() { "all".into() } else { "unread".into() });
    if view == "episodes" {
        view = "podcasts".into();
    }
    let feed_id = feed_id(db, p)?;
    let folder_id = match first_str(p, &["folder"]) {
        Some(n) => folder_id(db, &n)?,
        None => None,
    };
    let since = p.param_f64("since_hours").map(hours_ago);
    let limit = p.param_f64("limit").map(|l| l as i64).unwrap_or(20).clamp(1, 100);
    let list = store::items(db, USER, &ItemQuery { view: view.clone(), feed_id, folder_id, q: query, limit, offset: 0, since, oldest_first: false }).map_err(err)?;
    let counts = store::view_counts(db, USER).map_err(err)?;
    Ok(json!({
        "filter": view,
        "count": list.len(),
        "total_unread": counts["unread"],
        "items": list.iter().map(item_brief).collect::<Vec<_>>(),
    }))
}

fn read(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let mut it = target_item(db, p)?;
    let want_full = p.param_bool("full").unwrap_or(false);
    let mut note = None;
    if it.full_content.is_empty() && !it.url.is_empty() && (want_full || it.text().chars().count() < 600) {
        match c.block_on(service::extract_item(db, USER, &it.id))? {
            Ok(x) => it = x,
            Err(e) => note = Some(format!("full text unavailable: {e}")),
        }
    }
    if p.param_bool("mark_read").unwrap_or(true) && !it.read {
        store::mark(db, USER, std::slice::from_ref(&it.id), &Mark { read: Some(true), ..Default::default() }).map_err(err)?;
        it.read = true;
        changed();
    }
    let max = p.param_f64("max_chars").map(|m| m as usize).unwrap_or(12_000).clamp(500, 60_000);
    let text = it.text();
    let mut v = item_brief(&it);
    v["author"] = json!(it.author);
    v["text"] = json!(html::truncate(&text, max));
    v["truncated"] = json!(text.chars().count() > max);
    v["full_text"] = json!(!it.full_content.is_empty());
    if let Some(n) = note {
        v["note"] = json!(n);
    }
    Ok(v)
}

fn mark(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let n = if p.param_bool("all").unwrap_or(false) {
        let feed_id = feed_id(db, p)?;
        let folder_id = match first_str(p, &["folder"]) {
            Some(n) => Some(folder_id(db, &n)?.ok_or_else(|| ToolError::new(format!("no folder \"{n}\"")))?),
            None => None,
        };
        let before = p.param_f64("older_than_hours").map(hours_ago);
        store::mark_all_read(db, USER, feed_id.as_deref(), folder_id.as_deref(), before.as_deref()).map_err(err)?
    } else {
        let ids = ids_param(p);
        if ids.is_empty() {
            return Err(ToolError::new("item_ids required (or all: true)"));
        }
        let m = Mark { read: p.param_bool("read"), starred: p.param_bool("starred"), played: p.param_bool("played") };
        if m.read.is_none() && m.starred.is_none() && m.played.is_none() {
            return Err(ToolError::new("say what to mark: read, starred or played"));
        }
        store::mark(db, USER, &ids, &m).map_err(err)?
    };
    if n > 0 {
        changed();
    }
    Ok(json!({ "changed": n, "unread": store::view_counts(db, USER).map_err(err)?["unread"] }))
}

fn refresh(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let feed_id = feed_id(db, p)?;
    let r = c.block_on(service::refresh_now(db, USER, feed_id.as_deref()))?.map_err(err)?;
    changed();
    Ok(r)
}

fn suggestions(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let lang = first_str(p, &["lang", "language"]).unwrap_or_else(|| lite_ui::i18n::language().to_string());
    let feeds = store::feeds(c.db()?, USER).map_err(err)?;
    let list: Vec<Value> = suggest::starters(&lang)
        .into_iter()
        .map(|mut s| {
            let url = s["url"].as_str().unwrap_or("").to_string();
            s["subscribed"] = json!(feeds.iter().any(|f| f.url == url));
            s
        })
        .collect();
    Ok(json!({ "suggestions": list }))
}

/// A path inside the user's home (relative paths start there).
fn home_path(home: &Path, raw: &str) -> Result<PathBuf, ToolError> {
    let raw = raw.trim();
    let raw = raw.strip_prefix("~/").unwrap_or(raw);
    let p = PathBuf::from(raw);
    let joined = if p.is_absolute() { p } else { home.join(p) };
    if joined.components().any(|c| matches!(c, Component::ParentDir)) || !joined.starts_with(home) {
        return Err(ToolError::new("the path must be inside the home folder"));
    }
    Ok(joined)
}

fn user_home() -> PathBuf {
    service::home_for(USER, std::env::var("HOME").ok().as_deref())
}

fn opml(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let op = p.param_str("op").unwrap_or_else(|| "export".into());
    let path = home_path(&user_home(), &first_str(p, &["path", "file"]).unwrap_or_else(|| "feeds.opml".into()))?;
    let db = c.db()?;
    match op.as_str() {
        "import" => {
            let bytes = std::fs::read(&path).map_err(|e| ToolError::new(format!("cannot read {}: {e}", path.display())))?;
            let (added, skipped) = service::import_opml(db, USER, &parse::decode(&bytes, None)).map_err(err)?;
            if added > 0 {
                changed();
            }
            Ok(json!({ "op": "import", "added": added, "skipped": skipped }))
        }
        "export" => {
            let text = service::export_opml(db, USER).map_err(err)?;
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| ToolError::new(e.to_string()))?;
            }
            // Only OPML files, and never over one that is there: the path may come
            // from a text the assistant read.
            let mut path = path;
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("opml") || e.eq_ignore_ascii_case("xml")) {
                path.as_mut_os_string().push(".opml");
            }
            let path = lite_mcp::write_new(&path, text.as_bytes()).map_err(|e| ToolError::new(format!("{}: {e}", path.display())))?;
            Ok(json!({ "op": "export", "path": path.to_string_lossy() }))
        }
        other => Err(ToolError::new(format!("unknown op '{other}' (import or export)"))),
    }
}

fn settings(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let patch = SettingsPatch {
        refresh_minutes: p.param_f64("refresh_minutes").map(|x| x as i64),
        keep_days: p.param_f64("keep_days").map(|x| x as i64),
        keep_items: p.param_f64("keep_items").map(|x| x as i64),
        speed: p.param_f64("speed"),
        mark_on_scroll: p.param_bool("mark_on_scroll"),
        proxy_images: p.param_bool("proxy_images"),
    };
    let touched = patch.refresh_minutes.is_some()
        || patch.keep_days.is_some()
        || patch.keep_items.is_some()
        || patch.speed.is_some()
        || patch.mark_on_scroll.is_some()
        || patch.proxy_images.is_some();
    let s = store::save_settings(c.db()?, USER, &patch).map_err(err)?;
    if touched {
        changed();
    }
    Ok(s.json())
}

fn play(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let it = if first_str(p, &["item_id", "id", "query", "title"]).is_some() {
        target_item(db, p)?
    } else if let Some(pod) = first_str(p, &["podcast", "feed", "show"]) {
        let f = store::resolve_feed(db, USER, &pod).map_err(err)?;
        let eps = store::items(db, USER, &ItemQuery { view: "podcasts".into(), feed_id: Some(f.id.clone()), limit: 50, ..Default::default() }).map_err(err)?;
        eps.iter().find(|e| !e.played).or(eps.first()).cloned().ok_or_else(|| ToolError::new(format!("{} has no episodes", f.display_title())))?
    } else {
        store::queue(db, USER).map_err(err)?.into_iter().next().ok_or_else(|| ToolError::new("say which episode (item_id or podcast); the queue is empty"))?
    };
    if !it.is_media() {
        return Err(ToolError::new(format!("\"{}\" is an article, not an episode", it.title)));
    }
    let target = it.play_url();
    let from_start = p.param_bool("from_start").unwrap_or(false);
    let in_music = crate::play_in_music(&it, from_start);
    if !in_music && !crate::open_external(&target) {
        return Err(ToolError::new(format!("cannot open {target}")));
    }
    let mut v = item_brief(&it);
    v["play_url"] = json!(target);
    v["video"] = json!(it.is_video());
    v["image"] = json!(it.image_url);
    v["start_at"] = json!(if from_start || it.played { 0.0 } else { it.position });
    v["note"] = json!(if in_music { "Playing in Music's player." } else { "Opened in the system's media player." });
    Ok(v)
}

fn control(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let op = p.param_str("op").unwrap_or_else(|| "pause".into());
    if !["pause", "resume", "play", "stop", "next", "seek", "skip", "speed"].contains(&op.as_str()) {
        return Err(ToolError::new(format!("unknown op '{op}'")));
    }
    if op == "speed" {
        let speed = p.param_f64("value").unwrap_or(1.0).clamp(0.5, 3.0);
        store::save_settings(c.db()?, USER, &SettingsPatch { speed: Some(speed), ..Default::default() }).map_err(err)?;
        return Ok(json!({ "op": op, "value": speed }));
    }
    // Audio episodes play in Music's player: drive it when it runs.
    let cmd = match op.as_str() {
        "pause" => "pause".to_string(),
        "resume" | "play" => "play".to_string(),
        "stop" => "stop".to_string(),
        "next" => "next".to_string(),
        "seek" => format!("seek {}", p.param_f64("value").unwrap_or(0.0).max(0.0)),
        _ => {
            let by = p.param_f64("value").unwrap_or(30.0);
            format!("seek {}{}", if by < 0.0 { "-" } else { "+" }, by.abs())
        }
    };
    if lite_core::bus::send("lite-music-player", &cmd) {
        return Ok(json!({ "op": op, "done": true }));
    }
    Err(ToolError::new("nothing is playing in Music's player; a video plays in the system's media player, which controls it"))
}

fn queue(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let op = p.param_str("op").unwrap_or_else(|| "list".into());
    let db = c.db()?;
    let list = if op == "list" {
        store::queue(db, USER).map_err(err)?
    } else {
        let id = if op == "clear" { None } else { Some(target_item(db, p)?.id) };
        let list = store::queue_op(db, USER, &op, id.as_deref(), p.param_f64("index").map(|x| x as i64)).map_err(err)?;
        changed();
        list
    };
    Ok(json!({ "op": op, "queue": list.iter().map(item_brief).collect::<Vec<_>>() }))
}

fn download(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let it = target_item(db, p)?;
    if p.param_bool("delete").unwrap_or(false) {
        let it = c.block_on(service::delete_download(db, USER, &it.id))?.map_err(err)?;
        changed();
        let mut v = item_brief(&it);
        v["deleted"] = json!(true);
        return Ok(v);
    }
    let home = user_home();
    let (it, path) = service::queue_download(db, USER, &it.id, home.to_str()).map_err(err)?;
    if let Some(path) = path {
        // The window downloads it when it runs; else a thread here (an
        // unfinished download resumes when the window starts).
        if !lite_core::bus::send(APP, &format!("download {}", it.id)) {
            let (id, db_path) = (it.id.clone(), lite_core::paths::data_dir("feeds").join("feeds.db"));
            std::thread::Builder::new()
                .name("feeds-download".into())
                .spawn(move || {
                    let Ok(db) = Db::open_file(&db_path) else { return };
                    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                    rt.block_on(service::run_download(&db, USER, &id, &path));
                    changed();
                })
                .map_err(|e| ToolError::new(e.to_string()))?;
        }
        changed();
    }
    let it = store::item(db, USER, &it.id).map_err(err)?;
    let mut v = item_brief(&it);
    v["path"] = json!(it.download_path);
    v["state"] = json!(it.download_state);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_paths_stay_inside() {
        let home = PathBuf::from("/home/a");
        assert_eq!(home_path(&home, "Documents/feeds.opml").unwrap(), PathBuf::from("/home/a/Documents/feeds.opml"));
        assert_eq!(home_path(&home, "~/x.opml").unwrap(), PathBuf::from("/home/a/x.opml"));
        assert!(home_path(&home, "../b/x").is_err());
        assert!(home_path(&home, "/etc/passwd").is_err());
    }

    #[test]
    fn every_tool_has_a_description_and_schema() {
        let list = tools();
        assert_eq!(list.len(), 17);
        for t in list {
            let j = t.to_json();
            assert!(!j["description"].as_str().unwrap_or("").is_empty(), "{}", j["name"]);
            assert_eq!(j["inputSchema"]["type"], "object", "{}", j["name"]);
        }
    }
}
