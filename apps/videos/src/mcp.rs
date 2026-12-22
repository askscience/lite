//! `lite-videos --mcp`: Videos's tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Ported from LiteAura's agent tools
//! (`plugins/videos/src/tools`): same names, parameters and results, on the
//! store the window uses (`~/.local/share/lite/videos/videos.db`).
//!
//! In LiteAura `videos_play` and `videos_control` returned what the window
//! should do. Here they send it to the window over the bus (`play <json>`,
//! `control <json>`), starting it when needed; `videos_now_playing` reads
//! the state the window writes (`$XDG_RUNTIME_DIR/lite/videos-state.json`).

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lite_compat::Db;
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_videos_core::discover::{self, Query, Source};
use lite_videos_core::library::{self, Filter, Item};
use lite_videos_core::{paths, store};
use lite_ui::pinned;
use serde_json::{json, Value};

use crate::{model, APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");
/// The most video ids a playback carries.
const MAX_QUEUE: usize = 200;
/// Videos described to the model in a result.
const BRIEF: usize = 12;

pub const COMMANDS: &[&str] = &["play", "pause", "toggle", "stop", "next", "previous", "seek", "forward", "back", "volume", "mute", "unmute", "fullscreen", "exit_fullscreen", "speed", "subtitles"];

struct Ctx {
    db: OnceCell<Db>,
    rt: OnceCell<tokio::runtime::Runtime>,
    home: PathBuf,
}

impl Ctx {
    fn db(&self) -> Result<&Db, ToolError> {
        if let Some(db) = self.db.get() {
            return Ok(db);
        }
        let db = crate::open_db().map_err(ToolError::new)?;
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
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Videos");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// After a change: the window and its widget read their data again.
fn refresh() {
    lite_core::bus::send(APP, "refresh");
    crate::notify_widgets();
}

fn ids_param(p: &Value, key: &str) -> Vec<String> {
    p.param_str_list(key).unwrap_or_default()
}

fn s(p: &Value, key: &str) -> Option<String> {
    p.param_str(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn brief(items: &[Item]) -> Vec<Value> {
    items.iter().take(BRIEF).map(Item::brief).collect()
}

fn ci_contains(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(&needle.trim().to_lowercase())
}

struct Selection {
    items: Vec<Item>,
    label: String,
    start: usize,
}

/// What to play, in LiteAura's order: `video_ids`, `discover_ids`,
/// `path`/`paths`, `show` (+ `season`/`episode`, else the next episode),
/// `list`, `folder`, `view`, `query`.
fn select(c: &Ctx, p: &Value) -> Result<Selection, ToolError> {
    let db = c.db()?;
    let home = &c.home;
    let ids = ids_param(p, "video_ids");
    if !ids.is_empty() {
        let items = library::by_ids(db, USER, &ids)?;
        return Ok(Selection { label: format!("{} videos", items.len()), items, start: 0 });
    }
    let dids = ids_param(p, "discover_ids");
    if !dids.is_empty() {
        let (items, _) = c.block_on(discover::resolve(db, USER, &dids))??;
        let label = items.first().map(|i| i.title.clone()).unwrap_or_else(|| "free videos".into());
        return Ok(Selection { items, label, start: 0 });
    }
    let mut raw = ids_param(p, "paths");
    if let Some(one) = s(p, "path") {
        raw.insert(0, one);
    }
    if !raw.is_empty() {
        let (items, _) = c.block_on(library::open_paths(db, USER, home, &raw))??;
        let label = items.first().map(|i| i.title.clone()).unwrap_or_default();
        return Ok(Selection { items, label, start: 0 });
    }
    if let Some(show) = s(p, "show") {
        let shows = library::shows(db, USER, None)?;
        let names: Vec<String> = shows.as_array().into_iter().flatten().filter_map(|s| s["name"].as_str().map(str::to_string)).collect();
        let name = names
            .iter()
            .find(|n| n.to_lowercase() == show.to_lowercase())
            .or_else(|| names.iter().find(|n| ci_contains(n, &show)))
            .cloned()
            .ok_or_else(|| ToolError::new(format!("No show called \"{show}\" in the library. videos_search lists what is there.")))?;
        let eps = library::list(db, USER, &Filter { show: Some(name.clone()), limit: Some(5000), ..Default::default() })?;
        let season = p.param_u32("season").map(i64::from);
        let episode = p.param_u32("episode").map(i64::from);
        let start = match (season, episode) {
            (Some(s), Some(e)) => eps.iter().position(|x| x.season == s && x.episode == e),
            (Some(s), None) => eps.iter().position(|x| x.season == s),
            (None, Some(e)) => eps.iter().position(|x| x.episode == e),
            (None, None) => library::next_episode(&eps).and_then(|n| eps.iter().position(|x| x.id == n.id)),
        }
        .ok_or_else(|| ToolError::new(format!("{name} has no such episode.")))?;
        let ep = &eps[start];
        let label = format!("{name} S{:02}E{:02}", ep.season, ep.episode);
        return Ok(Selection { items: eps, label, start });
    }
    if let Some(name) = s(p, "list") {
        let (id, lname) = store::find(db, USER, &name)?.ok_or_else(|| ToolError::new(format!("No list called \"{name}\". videos_lists lists them.")))?;
        let items = store::items(db, USER, &id)?;
        return Ok(Selection { items, label: format!("list {lname}"), start: 0 });
    }
    if let Some(f) = s(p, "folder") {
        let dir = paths::resolve_folder(home, &f).map_err(ToolError::new)?;
        let items = library::under(db, USER, &dir)?;
        return Ok(Selection { items, label: paths::display_folder(home, &dir), start: 0 });
    }
    if let Some(view) = s(p, "view") {
        let items = library::list(db, USER, &Filter { view: Some(view.clone()), limit: Some(200), ..Default::default() })?;
        return Ok(Selection { items, label: view, start: 0 });
    }
    if let Some(q) = s(p, "query") {
        let items = library::list(db, USER, &Filter { q: Some(q.clone()), limit: Some(200), ..Default::default() })?;
        if items.is_empty() {
            return Err(ToolError::new(format!("No video matching \"{q}\" in the library. For free films and clips online, use videos_discover.")));
        }
        return Ok(Selection { label: items[0].title.clone(), items, start: 0 });
    }
    Err(ToolError::new("Say what to play: video_ids, discover_ids, path, show, list, folder, view or query."))
}

fn play(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let sel = select(c, p)?;
    if sel.items.is_empty() {
        return Err(ToolError::new(format!("Nothing to play for {}. The library may be empty: videos_library shows the folders and can scan them.", sel.label)));
    }
    let ids: Vec<&str> = sel.items.iter().take(MAX_QUEUE).map(|v| v.id.as_str()).collect();
    let start = sel.start.min(ids.len().saturating_sub(1));
    let mut msg = json!({ "video_ids": ids, "start": start, "fullscreen": p.param_bool("fullscreen").unwrap_or(false) });
    let mut data = json!({
        "label": sel.label,
        "count": sel.items.len(),
        "video_ids": ids,
        "start": start,
        "fullscreen": msg["fullscreen"],
        "videos": brief(&sel.items[start..]),
    });
    if let Some(at) = p.param_f64("start_at_s").filter(|v| *v >= 0.0) {
        msg["start_at_s"] = json!(at);
        data["start_at_s"] = json!(at);
    }
    lite_core::bus::send_or_start(APP, &format!("play {msg}"));
    Ok(data)
}

fn control(_c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let command = p.param_str("command").unwrap_or_default().trim().to_lowercase();
    if !COMMANDS.contains(&command.as_str()) {
        return Err(ToolError::new(format!("Unknown command \"{command}\". Use one of: {}.", COMMANDS.join(", "))));
    }
    let value = p.get("value").cloned().unwrap_or(Value::Null);
    let msg = json!({ "command": command, "value": value });
    if !lite_core::bus::send(APP, &format!("control {msg}")) {
        return Err(ToolError::new("No video is playing: the Videos window is closed."));
    }
    Ok(msg)
}

fn now_playing(_c: &Ctx, _p: &Value) -> Result<Value, ToolError> {
    let none = json!({ "kind": "none", "playing": false, "state": "stopped" });
    if !lite_core::bus::send(APP, "ping") {
        return Ok(none);
    }
    Ok(std::fs::read_to_string(crate::state_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(none))
}

fn search(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let limit = i64::from(p.param_u32("limit").unwrap_or(20)).clamp(1, 100);
    let q = s(p, "query");
    let f = Filter { q: q.clone(), view: s(p, "view"), show: s(p, "show"), limit: Some(limit), ..Default::default() };
    let items = library::list(db, USER, &f)?;
    let shows = library::shows(db, USER, q.as_deref())?;
    let shows: Vec<Value> = shows.as_array().into_iter().flatten().take(BRIEF).map(|s| json!({ "name": s["name"], "episodes": s["episodes"], "watched": s["watched"] })).collect();
    let empty = items.is_empty() && shows.is_empty();
    let mut data = json!({
        "videos": items.iter().map(Item::brief).collect::<Vec<_>>(),
        "shows": shows,
        "summary": library::summary(db, USER)?,
    });
    if empty {
        data["hint"] = json!("Nothing in the library: try fewer words, videos_library to scan the folders, or videos_discover for free videos online.");
    }
    Ok(data)
}

fn discover_tool(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let source = match s(p, "source") {
        Some(name) => Source::parse(&name).ok_or_else(|| ToolError::new(format!("Unknown source \"{name}\": use youtube, archive, peertube, commons, nasa, ted or podcast.")))?,
        None => Source::Archive,
    };
    let q = Query { view: p.param_str("view").unwrap_or_default().to_lowercase(), query: p.param_str("query").unwrap_or_default().chars().take(200).collect(), limit: p.param_u32("limit").unwrap_or(15) as usize, offset: 0 };
    let page = c.block_on(discover::browse(source, &q))??;
    let mut data = json!({
        "source": source.key(),
        "source_name": source.name(),
        "view": page.view,
        "videos": page.videos.iter().take(20).map(discover::brief).collect::<Vec<_>>(),
    });
    if page.videos.is_empty() {
        data["hint"] = json!("Nothing found: try fewer words, another view or another source.");
    }
    Ok(data)
}

fn lists(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let action = p.param_str("action").unwrap_or_else(|| "list".into()).to_lowercase();
    let mut ids = ids_param(p, "video_ids");
    let dids = ids_param(p, "discover_ids");
    if !dids.is_empty() {
        let (items, _) = c.block_on(discover::resolve(db, USER, &dids))??;
        ids.extend(items.into_iter().map(|i| i.id));
    }
    let named = || -> Result<Option<(String, String)>, ToolError> {
        match s(p, "list") {
            Some(n) => Ok(store::find(db, USER, &n)?),
            None => Ok(Some((store::later_id(db, USER)?, "Watch later".into()))),
        }
    };
    let out = match action.as_str() {
        "create" => {
            let name = s(p, "name").or_else(|| s(p, "list")).unwrap_or_default();
            let id = store::create(db, USER, &name)?;
            if !ids.is_empty() {
                store::add(db, USER, &id, &ids)?;
            }
            refresh();
            json!({ "action": "create", "id": id, "name": name })
        }
        "add" | "remove" | "show" | "delete" => {
            let Some((id, name)) = named()? else {
                return Err(ToolError::new("No such list. Use action list to see them."));
            };
            match action.as_str() {
                "add" => {
                    let added = store::add(db, USER, &id, &ids)?;
                    refresh();
                    json!({ "action": "add", "id": id, "name": name, "added": added })
                }
                "remove" => {
                    for v in &ids {
                        store::remove_video(db, USER, &id, v)?;
                    }
                    refresh();
                    json!({ "action": "remove", "id": id, "name": name })
                }
                "delete" => {
                    store::delete(db, USER, &id)?;
                    refresh();
                    json!({ "action": "delete", "id": id, "name": name })
                }
                _ => {
                    let items = store::items(db, USER, &id)?;
                    json!({ "action": "show", "id": id, "name": name, "videos": items.iter().take(40).map(Item::brief).collect::<Vec<_>>(), "count": items.len() })
                }
            }
        }
        _ => json!({ "action": "list", "lists": store::lists(db, USER)? }),
    };
    Ok(out)
}

fn library_tool(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let home: &Path = &c.home;
    let action = p.param_str("action").unwrap_or_else(|| "status".into()).to_lowercase();
    if action == "set_folders" {
        let folders = ids_param(p, "folders");
        if folders.is_empty() {
            return Err(ToolError::new("Give `folders`, e.g. [\"~/Videos\"]."));
        }
        library::set_folders(db, USER, home, &folders)?;
    }
    if action == "scan" || action == "set_folders" {
        let full = p.param_bool("full").unwrap_or(false);
        // The window scans when it runs; else this process does, now.
        if !lite_core::bus::send(APP, if full { "scan full" } else { "scan" }) {
            library::begin_scan(USER);
            c.block_on(library::scan(db, USER, home, full))??;
            refresh();
        }
    }
    Ok(json!({
        "action": action,
        "summary": library::summary(db, USER)?,
        "scan": library::scan_status(USER),
        "library": library::folders_json(db, USER, home),
    }))
}

fn pins(_c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    lite_ui::i18n::load(APP, include_str!("../i18n/en.json"));
    let groups = model::tag_groups(&[]);
    pinned::tool(APP, p, &groups, true).map_err(ToolError::new)
}

type Run = fn(&Ctx, &Value) -> Result<Value, ToolError>;

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx { db: OnceCell::new(), rt: OnceCell::new(), home: crate::home_dir() });
    let tool = |name: &str, run: Run| {
        let c = ctx.clone();
        Tool::new(name, move |a| run(&c, a))
    };
    let ids = json!({ "type": ["array", "string"], "items": { "type": "string" } });
    vec![
        tool("videos_control", control)
            .description("Control the Videos player: seek takes seconds from the start, forward/back seconds (default 10), volume 0 to 100, speed 0.25 to 3, subtitles `off` or a language code.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "enum": COMMANDS },
                    "value": { "type": ["number", "string"] }
                },
                "required": ["command"]
            })),
        tool("videos_discover", discover_tool)
            .description("Find free, legal videos to stream (not the user's own): YouTube, the Internet Archive (public-domain films, cartoons, documentaries, classic TV, silent films), PeerTube, Wikimedia Commons, NASA, TED talks and video podcasts. Returns ids for videos_play discover_ids.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "source": { "type": "string", "enum": ["archive", "youtube", "peertube", "commons", "nasa", "ted", "podcast"], "default": "archive" },
                    "query": { "type": "string" },
                    "view": { "type": "string", "description": "archive: films, animation, documentary, tv, silent, scifi, comedy; youtube: trending, music, gaming, news, science, documentary; peertube: popular, recent, films, science, education, animals, art; commons: nature, space, history, animals, science, cities; nasa: space, earth, mars, moon, launches, telescopes; ted: latest, science, society, education, arts, kids, music, news, teded; podcast: latest." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 15 }
                }
            }))
            .read_only()
            .open_world(),
        tool("videos_library", library_tool)
            .description("The video library's folders and size, and scanning them: action status (default), scan, or set_folders with folders [\"~/Videos\", ...]; full reads every file again.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "scan", "set_folders"], "default": "status" },
                    "folders": ids,
                    "full": { "type": "boolean" }
                }
            })),
        tool("videos_lists", lists)
            .description("The user's video lists (Watch later and their own): list (default), show a list's videos, add, remove, create, delete. list names one (Watch later when left out).")
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "show", "add", "remove", "create", "delete"], "default": "list" },
                    "list": { "type": "string" },
                    "name": { "type": "string", "description": "For create." },
                    "video_ids": ids,
                    "discover_ids": ids
                }
            }))
            .destructive(),
        tool("videos_now_playing", now_playing)
            .description("What the Videos window is playing (title, show, position, duration, volume, speed, fullscreen, subtitles).")
            .schema(json!({ "type": "object", "properties": {} }))
            .read_only(),
        tool("videos_pins", pins).title("Pinned tags").description(pinned::TOOL_ABOUT).schema(pinned::tool_schema()),
        tool("videos_play", play)
            .description("Play videos in the Videos window, resuming where the user left off. Give one of video_ids (from videos_search), discover_ids (from videos_discover), path/paths (files or folders in the home), show (+ season, episode; alone the next episode to watch), list, folder, view or query.")
            .aliases(&["play_video", "watch_video"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "video_ids": ids,
                    "discover_ids": ids,
                    "path": { "type": "string", "description": "A video file or folder in the home, e.g. Downloads/clip.mp4; played even outside the library." },
                    "paths": ids,
                    "show": { "type": "string" },
                    "season": { "type": "integer", "minimum": 0 },
                    "episode": { "type": "integer", "minimum": 0 },
                    "list": { "type": "string", "description": "Watch later or a list's name." },
                    "folder": { "type": "string" },
                    "view": { "type": "string", "enum": ["continue", "recent", "favorites", "unwatched", "films"] },
                    "query": { "type": "string" },
                    "start_at_s": { "type": "number", "minimum": 0 },
                    "fullscreen": { "type": "boolean" }
                }
            })),
        tool("videos_search", search)
            .description("Search the user's own videos (titles, shows, file names) or list a view; show lists its episodes. Returns videos with ids and the matching shows.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "view": { "type": "string", "enum": ["continue", "recent", "favorites", "unwatched", "films", "added"] },
                    "show": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                }
            }))
            .read_only(),
    ]
}
