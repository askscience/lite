//! `lite-photos --mcp`: the Photos tools for AI clients, over MCP on stdin
//! and stdout (docs/mcp.md). Ported from LiteAura's photos agent tools
//! (`plugins/photos/src/tools`): same names, parameters and results, on the
//! window's store (`~/.local/share/lite/photos/photos.db`).
//!
//! `photos_show` sends the window `view {json}` (starting it when it is not
//! running). The `image_*` tools of LiteAura's editor work on the photo's
//! edit recipe (`lite_photos_core::edit`): `image_id` is the photo id, the
//! operations are the ones the Lite editor has (the eight dials, quarter
//! turns, flips, crop, reset), `image_export` renders a copy into Pictures
//! and `image_delete` drops the recipe (the photo stays). Search, show and
//! albums are open-world: a place name is looked up on OpenStreetMap when the
//! user turned online place names on.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lite_compat::{AppError, Db};
use lite_mcp::{ServerInfo, Tool, ToolError};
use lite_photos_core::edit::{self, Crop, Recipe, DIAL_ORDER, DIAL_RANGE, RATIOS};
use lite_photos_core::store::{self, Filter, Item};
use lite_photos_core::{library, media, ops, paths, places};
use lite_ui::pinned;
use serde_json::{json, Value};

use crate::{APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");
/// Items described to the model in a result (the rest are counted).
const BRIEF: usize = 15;
/// Ids a show result hands the window.
const MAX_IDS: usize = 2000;

struct Ctx {
    db: OnceCell<Db>,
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
}

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Photos");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// After a change: the window and its widgets read their data again.
fn refresh() {
    lite_core::bus::send(APP, "refresh");
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

fn err(e: AppError) -> ToolError {
    ToolError::new(e.to_string())
}

/// Ids as a list, a comma string or one number (LiteAura's `ids_of`).
pub fn ids_of(v: &Value) -> Vec<i64> {
    match v {
        Value::Array(a) => a.iter().filter_map(|x| x.as_i64().or_else(|| x.as_str()?.trim().parse().ok())).take(10_000).collect(),
        Value::String(s) => s.split(',').filter_map(|x| x.trim().parse().ok()).take(10_000).collect(),
        Value::Number(n) => n.as_i64().into_iter().collect(),
        _ => Vec::new(),
    }
}

fn ids(p: &Value, key: &str) -> Vec<i64> {
    p.get(key).map(ids_of).unwrap_or_default()
}

fn s(p: &Value, key: &str) -> Option<String> {
    p.get(key).and_then(Value::as_str).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn flag(p: &Value, key: &str) -> Option<bool> {
    match p.get(key)? {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.as_str() {
            "true" | "1" | "yes" => Some(true),
            "false" | "0" | "no" => Some(false),
            _ => None,
        },
        Value::Number(n) => Some(n.as_f64() != Some(0.0)),
        _ => None,
    }
}

/// The filter the params describe (LiteAura's `filter_from`); the window
/// reads `view {json}` with it too.
pub fn filter_of(p: &Value) -> Filter {
    let list = ids(p, "ids");
    Filter {
        view: s(p, "view"),
        album: s(p, "album"),
        ids: (!list.is_empty()).then(|| list.iter().map(i64::to_string).collect::<Vec<_>>().join(",")),
        q: s(p, "text").or_else(|| s(p, "query")),
        from: s(p, "from"),
        to: s(p, "to"),
        day: s(p, "day"),
        place: s(p, "place"),
        camera: s(p, "camera"),
        favorites: flag(p, "favorites"),
        kind: s(p, "kind"),
        ..Default::default()
    }
}

fn filtered(f: &Filter) -> bool {
    f.ids.is_some() || f.q.is_some() || f.from.is_some() || f.to.is_some() || f.place.is_some() || f.album.is_some() || f.camera.is_some() || f.kind.is_some() || f.favorites.is_some() || f.day.is_some()
}

/// Words for what a filter selects ("in Roma, from 2026-06-01 to ...").
pub fn describe(f: &Filter) -> String {
    let mut parts = Vec::new();
    match f.view.as_deref() {
        Some("favorites") => parts.push("favourites".to_string()),
        Some("videos") => parts.push("videos".to_string()),
        Some("recent") => parts.push("recently added".to_string()),
        Some("trash") => parts.push("in the trash".to_string()),
        _ => {}
    }
    if let Some(a) = &f.album {
        parts.push(format!("album {a}"));
    }
    if let Some(p) = &f.place {
        parts.push(format!("in {p}"));
    }
    match (&f.from, &f.to) {
        (Some(a), Some(b)) => parts.push(format!("from {a} to {b}")),
        (Some(a), None) => parts.push(format!("since {a}")),
        (None, Some(b)) => parts.push(format!("until {b}")),
        _ => {}
    }
    if let Some(c) = &f.camera {
        parts.push(format!("taken with {c}"));
    }
    if let Some(q) = &f.q {
        parts.push(format!("matching \"{q}\""));
    }
    if parts.is_empty() {
        "all photos".into()
    } else {
        parts.join(", ")
    }
}

/// Runs a filter: the full id list and the first items. A place name is
/// looked up online only when the user turned online place names on.
fn search(c: &Ctx, mut f: Filter) -> Result<(Filter, Vec<i64>, Vec<Item>), ToolError> {
    let db = c.db()?;
    if f.place.is_some() && library::online_places(db, USER) {
        places::prepare(db, USER, &mut f, &mut |u| crate::indexer::fetch_json(u));
    }
    let list = store::list(db, USER, &f).map_err(err)?;
    let found: Vec<i64> = list.iter().filter_map(|v| v[0].as_i64()).collect();
    let items = store::list_full(db, USER, &c.home, &f, BRIEF as i64).map_err(err)?;
    Ok((f, found, items))
}

fn span(db: &Db, found: &[i64]) -> Option<Value> {
    let first = store::item(db, USER, *found.last()?).ok()??;
    let last = store::item(db, USER, *found.first()?).ok()??;
    Some(json!({ "first": first.taken_at, "last": last.taken_at }))
}

fn pins(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    lite_ui::i18n::load(APP, include_str!("../i18n/en.json"));
    let db = c.db()?;
    pinned::tool(APP, p, &crate::tag_groups(&crate::albums_of(db), &crate::places_of(db)), true).map_err(ToolError::new)
}

type Run = fn(&Ctx, &Value) -> Result<Value, ToolError>;

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx { db: OnceCell::new(), home: crate::home_dir() });
    let tool = |name: &str, run: Run| {
        let c = ctx.clone();
        Tool::new(name, move |a| run(&c, a))
    };
    let filters = json!({
        "text": { "type": "string", "description": "Free text: file names, folders, cameras, places, albums, years, month names." },
        "from": { "type": "string", "description": "YYYY-MM-DD, YYYY-MM or YYYY, inclusive." },
        "to": { "type": "string", "description": "YYYY-MM-DD, YYYY-MM or YYYY, inclusive." },
        "place": { "type": "string", "description": "City, region or country, any language." },
        "album": { "type": "string", "description": "Album name or id." },
        "camera": { "type": "string" },
        "kind": { "type": "string", "enum": ["photo", "video"] },
        "favorites": { "type": "boolean" },
        "view": { "type": "string", "enum": ["all", "recent", "favorites", "videos", "trash"] },
        "ids": { "type": "array", "items": { "type": "integer" } }
    });
    let with = |extra: Value| {
        let mut props = filters.as_object().cloned().unwrap_or_default();
        if let Value::Object(m) = extra {
            props.extend(m);
        }
        json!({ "type": "object", "properties": props })
    };
    let id_schema = json!({ "type": "object", "properties": { "id": { "type": "integer" } }, "required": ["id"] });
    let image_id = json!({ "type": ["string", "integer"], "description": "The photo id; default the last edited photo." });
    vec![
        tool("image_delete", image_delete)
            .description("Drop a photo's saved edit (the photo itself stays). Needs confirm: true.")
            .aliases(&["delete_image", "remove_image"])
            .schema(json!({ "type": "object", "properties": { "image_id": image_id, "confirm": { "type": "boolean" } }, "required": ["image_id", "confirm"] }))
            .destructive(),
        tool("image_edit", image_edit)
            .description("Edit a photo non-destructively with an ordered list of operations: the dials (brightness, contrast, exposure, vibrance, saturation, blur, sharpen, vignette), rotate, flip_h, flip_v, crop, reset. See the skill for parameters.")
            .aliases(&["apply_effect", "apply_filter", "image_undo", "image_crop", "image_annotate"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "image_id": image_id,
                    "operations": { "type": "array", "items": { "type": "object", "properties": { "op": { "type": "string" } }, "required": ["op"] } }
                },
                "required": ["operations"]
            })),
        tool("image_export", image_export)
            .description("Save the edited photo as a new file (default in Pictures); returns the path.")
            .aliases(&["export_image", "save_image_as", "image_save_copy"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "image_id": image_id,
                    "format": { "type": "string", "enum": ["png", "jpeg"] },
                    "quality": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "name": { "type": "string" }
                }
            })),
        tool("image_get", image_get)
            .description("A photo's edit: image_id, title, width and height of the result, adjust dials, rotate, flips, crop.")
            .aliases(&["get_image", "image_info"])
            .schema(json!({ "type": "object", "properties": { "image_id": image_id } }))
            .read_only(),
        tool("image_list", image_list)
            .description("The photos with a saved edit, newest first.")
            .aliases(&["list_images", "images"])
            .read_only(),
        tool("photos_albums", albums)
            .description("List, create, add to, remove from, rename, delete albums or set a cover. add and create also take the search filters instead of ids.")
            .aliases(&["photos_album"])
            .schema(with(json!({
                "action": { "type": "string", "enum": ["list", "create", "add", "remove", "rename", "delete", "cover"], "default": "list" },
                "album": { "type": "string", "description": "Name or id." },
                "name": { "type": "string", "description": "For create and rename." }
            })))
            .open_world(),
        tool("photos_export", export)
            .description("Copy photos into a folder of the home, to share or send them.")
            .schema(json!({
                "type": "object",
                "properties": { "ids": { "type": "array", "items": { "type": "integer" } }, "folder": { "type": "string", "description": "e.g. ~/Desktop/Rome" } },
                "required": ["ids", "folder"]
            })),
        tool("photos_favorite", favorite)
            .description("Mark photos as favourites or unmark them.")
            .schema(json!({
                "type": "object",
                "properties": { "ids": { "type": "array", "items": { "type": "integer" } }, "on": { "type": "boolean", "default": true } },
                "required": ["ids"]
            }))
            .idempotent(),
        tool("photos_get", get)
            .description("Everything about one photo or video: date, place and coordinates, camera, lens, exposure, size, path, albums, favourite.")
            .schema(id_schema.clone())
            .read_only(),
        tool("photos_library", library_tool)
            .description("The library's state and folders; scan for new photos, add or remove a folder, turn cameras and cards or online place names on or off.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "scan", "add_folder", "remove_folder"], "default": "status" },
                    "folder": { "type": "string" },
                    "include_drives": { "type": "boolean" },
                    "online_places": { "type": "boolean" }
                }
            })),
        tool("photos_pins", pins).title("Pinned tags").description(pinned::TOOL_ABOUT).schema(pinned::tool_schema()),
        tool("photos_places", places_tool).description("Where the geotagged photos were taken (place, country, count) and the cameras used.").read_only(),
        tool("photos_rotate", rotate)
            .description("Rotate a photo a quarter turn (lossless in JPEG files).")
            .schema(json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer" },
                    "direction": { "type": "string", "enum": ["right", "left"], "default": "right" },
                    "turns": { "type": "integer", "default": 1 }
                },
                "required": ["id"]
            })),
        tool("photos_search", search_tool)
            .description("Find photos and videos by date, place, album, camera, text, favourites or kind; returns the count, the date span and the first photos.")
            .aliases(&["photo_search", "search_photos"])
            .schema(with(json!({ "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 15 } })))
            .read_only()
            .open_world(),
        tool("photos_show", show)
            .description("Open the Photos window on photos: the photos_search filters or ids, plus title, viewer (first one full screen) and slideshow. No filter opens the library.")
            .aliases(&["show_photos", "photos_open", "open_photos"])
            .schema(with(json!({
                "title": { "type": "string" },
                "viewer": { "type": "boolean" },
                "slideshow": { "type": "boolean" }
            })))
            .open_world(),
        tool("photos_trash", trash)
            .description("Move photos to the trash (restorable), restore them, delete them for good or empty the trash. delete and empty are permanent: only on the user's explicit request.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["trash", "restore", "delete", "empty"], "default": "trash" },
                    "ids": { "type": "array", "items": { "type": "integer" } }
                }
            }))
            .destructive(),
    ]
}

/* ---------- photos_* ---------- */

fn search_tool(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let (f, found, items) = search(c, filter_of(p))?;
    let limit = p.get("limit").and_then(Value::as_u64).unwrap_or(BRIEF as u64).clamp(1, 50) as usize;
    Ok(json!({
        "selection": describe(&f),
        "count": found.len(),
        "span": span(c.db()?, &found),
        "photos": items.iter().take(limit).map(Item::brief).collect::<Vec<_>>(),
        "ids": found.iter().take(200).collect::<Vec<_>>(),
    }))
}

fn show(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let f = filter_of(p);
    let unfiltered = !filtered(&f);
    let (f, found, items) = search(c, f)?;
    if found.is_empty() && !unfiltered {
        return Err(ToolError::new(format!("No photos match ({}).", describe(&f))));
    }
    let title = s(p, "title").unwrap_or_else(|| describe(&f));
    let viewer = flag(p, "viewer").unwrap_or(found.len() == 1);
    let slideshow = flag(p, "slideshow").unwrap_or(false);
    let shown: Vec<i64> = if unfiltered { Vec::new() } else { found.iter().take(MAX_IDS).copied().collect() };
    // The window gets the ids found here (a place name is already resolved).
    let msg = if unfiltered {
        json!({ "view": f.view.clone().unwrap_or_else(|| "all".into()), "viewer": viewer, "slideshow": slideshow })
    } else {
        json!({ "ids": shown, "title": title, "viewer": viewer, "slideshow": slideshow })
    };
    let msg = format!("view {msg}");
    if !lite_core::bus::send(APP, &msg) && std::env::var_os("WAYLAND_DISPLAY").is_some() {
        lite_core::bus::send_or_start(APP, &msg);
    }
    Ok(json!({
        "selection": describe(&f),
        "title": title,
        "count": found.len(),
        "view": if unfiltered { f.view.clone().unwrap_or_else(|| "all".into()) } else { "results".into() },
        "viewer": viewer,
        "slideshow": slideshow,
        "photos": items.iter().take(5).map(Item::brief).collect::<Vec<_>>(),
    }))
}

fn get(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let id = ids(p, "id").first().copied().ok_or_else(|| ToolError::new("id required (from photos_search)"))?;
    let mut v = store::item_json(c.db()?, USER, &c.home, id).map_err(err)?;
    if let Some(o) = v.as_object_mut() {
        for k in ["thumb_url", "file_url", "download_url", "display_url", "display_rotation", "mime"] {
            o.remove(k);
        }
        if let Some(r) = edit::load(c.db()?, USER, id) {
            o.insert("edit".into(), r.json());
        }
    }
    Ok(v)
}

fn albums(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let action = s(p, "action").unwrap_or_else(|| "list".into());
    let album_of = |name: Option<String>| -> Result<(i64, String), ToolError> {
        let name = name.ok_or_else(|| ToolError::new("album required"))?;
        store::find_album(db, USER, &name).map_err(err)?.ok_or_else(|| ToolError::new(format!("No album called \"{name}\". Use photos_albums to list them.")))
    };
    // Photos named by ids or filters, never the whole library by accident.
    let pick = || -> Result<Vec<i64>, ToolError> {
        let mut f = filter_of(p);
        f.album = None;
        if !filtered(&f) {
            return Ok(Vec::new());
        }
        Ok(search(c, f)?.1)
    };
    let out = match action.as_str() {
        "create" => {
            let name = s(p, "name").or_else(|| s(p, "album")).ok_or_else(|| ToolError::new("name required"))?;
            let id = store::create_album(db, USER, &name).map_err(err)?;
            let added = store::album_add(db, USER, id, &pick()?).map_err(err)?;
            json!({ "album_id": id, "name": name, "added": added, "message": format!("Created the album {name} with {added} photos") })
        }
        "add" => {
            let (id, name) = album_of(s(p, "album"))?;
            let list = pick()?;
            if list.is_empty() {
                return Err(ToolError::new("no photos to add: give ids or search filters"));
            }
            let added = store::album_add(db, USER, id, &list).map_err(err)?;
            json!({ "album_id": id, "name": name, "added": added, "message": format!("Added {added} photos to {name}") })
        }
        "remove" => {
            let (id, name) = album_of(s(p, "album"))?;
            let removed = store::album_remove(db, USER, id, &ids(p, "ids")).map_err(err)?;
            json!({ "album_id": id, "name": name, "removed": removed, "message": format!("Removed {removed} photos from {name}") })
        }
        "rename" => {
            let (id, old) = album_of(s(p, "album"))?;
            let name = s(p, "name").ok_or_else(|| ToolError::new("name required"))?;
            store::rename_album(db, USER, id, &name).map_err(err)?;
            json!({ "album_id": id, "name": name, "message": format!("Renamed {old} to {name}") })
        }
        "delete" => {
            let (id, name) = album_of(s(p, "album"))?;
            store::delete_album(db, USER, id).map_err(err)?;
            json!({ "album_id": id, "deleted": true, "message": format!("Deleted the album {name} (the photos stay in the library)") })
        }
        "cover" => {
            let (id, name) = album_of(s(p, "album"))?;
            let cover = ids(p, "ids").first().copied().or_else(|| ids(p, "id").first().copied());
            store::set_cover(db, USER, id, cover).map_err(err)?;
            json!({ "album_id": id, "cover_id": cover, "message": format!("Set the cover of {name}") })
        }
        _ => {
            let list = store::albums(db, USER).map_err(err)?;
            let brief: Vec<Value> = list.iter().map(|a| json!({ "id": a["id"], "name": a["name"], "count": a["count"] })).collect();
            return Ok(json!({ "albums": brief, "message": format!("{} albums", brief.len()) }));
        }
    };
    refresh();
    Ok(out)
}

fn favorite(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let list = ids(p, "ids");
    if list.is_empty() {
        return Err(ToolError::new("ids required"));
    }
    let on = flag(p, "on").unwrap_or(true);
    let n = store::set_favorite(c.db()?, USER, &list, on).map_err(err)?;
    refresh();
    Ok(json!({ "changed": n, "favorite": on, "ids": list }))
}

fn trash(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let list = ids(p, "ids");
    let action = s(p, "action").unwrap_or_else(|| "trash".into());
    if action != "empty" && list.is_empty() {
        return Err(ToolError::new("ids required"));
    }
    let out = match action.as_str() {
        "restore" => json!({ "restored": ops::restore(db, USER, &c.home, &list).map_err(err)? }),
        "delete" => json!({ "deleted": ops::delete_forever(db, USER, &c.home, &list).map_err(err)? }),
        "empty" => json!({ "deleted": ops::empty_trash(db, USER, &c.home).map_err(err)? }),
        _ => json!({ "trashed": ops::trash(db, USER, &c.home, &list).map_err(err)?, "trash": ops::trash_display(&c.home) }),
    };
    refresh();
    Ok(out)
}

fn rotate(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let id = ids(p, "id").first().copied().ok_or_else(|| ToolError::new("id required"))?;
    let mut turns = p.get("turns").and_then(Value::as_f64).map(|t| t as i64).unwrap_or(1);
    if s(p, "direction").as_deref() == Some("left") {
        turns = -turns;
    }
    let r = ops::rotate(c.db()?, USER, &c.home, id, turns).map_err(err)?;
    refresh();
    Ok(r)
}

fn places_tool(c: &Ctx, _: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let p = store::places(db, USER).map_err(err)?;
    let list: Vec<Value> = p["places"]
        .as_array()
        .map(|a| {
            a.iter()
                .take(60)
                .map(|g| {
                    let name = g["name"].as_str().unwrap_or("");
                    let place = if name.is_empty() { json!(format!("{:.3}, {:.3}", g["lat"].as_f64().unwrap_or(0.0), g["lon"].as_f64().unwrap_or(0.0))) } else { g["name"].clone() };
                    json!({ "place": place, "country": g["country"], "count": g["count"] })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({ "places": list, "unnamed_pending": places::pending_count(db), "cameras": store::cameras(db, USER).map_err(err)? }))
}

fn export(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let list = ids(p, "ids");
    let folder = s(p, "folder").ok_or_else(|| ToolError::new("folder required"))?;
    if list.is_empty() {
        return Err(ToolError::new("ids required"));
    }
    let f = Filter { ids: Some(list.iter().map(i64::to_string).collect::<Vec<_>>().join(",")), ..Default::default() };
    let items = store::list_full(c.db()?, USER, &c.home, &f, 5000).map_err(err)?;
    let (shown, n) = ops::export_to_folder(&c.home, &items, &folder).map_err(err)?;
    Ok(json!({ "folder": shown, "copied": n }))
}

fn library_tool(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let action = s(p, "action");
    match action.as_deref() {
        Some("add_folder") => {
            let f = s(p, "folder").ok_or_else(|| ToolError::new("folder required"))?;
            library::add_folder(db, USER, &c.home, &f).map_err(err)?;
        }
        Some("remove_folder") => {
            let f = s(p, "folder").ok_or_else(|| ToolError::new("folder required"))?;
            library::remove_folder(db, USER, &c.home, &f).map_err(err)?;
        }
        _ => {}
    }
    for key in ["include_drives", "online_places"] {
        if let Some(v) = flag(p, key) {
            library::set_setting(db, USER, key, if v { "1" } else { "0" }).map_err(err)?;
        }
    }
    let wants_scan = matches!(action.as_deref(), Some("scan" | "add_folder" | "remove_folder")) || flag(p, "include_drives").is_some();
    let mut scanned = Value::Null;
    let mut started = false;
    if wants_scan {
        // A running window scans in its low-priority indexer; else scan here.
        if lite_core::bus::send(APP, "scan") {
            started = true;
        } else {
            let report = library::scan(db, USER, &c.home, false).map_err(err)?;
            scanned = serde_json::to_value(report).unwrap_or(Value::Null);
            let _ = library::set_setting(db, USER, "last_scan", &library::now_secs().to_string());
            lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
        }
    } else if action.is_some() || flag(p, "online_places").is_some() {
        refresh();
    }
    Ok(json!({
        "summary": store::summary(db, USER).map_err(err)?,
        "last_scan": library::setting(db, USER, "last_scan").and_then(|s| s.parse::<i64>().ok()),
        "places_pending": places::pending_count(db),
        "library": library::folders_json(db, USER, &c.home),
        "decoders": { "ffmpeg": media::has_ffmpeg(), "ffprobe": media::has_ffprobe() },
        "scan_started": started,
        "scanned": scanned,
    }))
}

/* ---------- image_*: the photo's edit recipe ---------- */

/// The photo an image tool works on: `image_id`, else the last edited one.
fn image_of(c: &Ctx, p: &Value) -> Result<Item, ToolError> {
    let db = c.db()?;
    let id = match p.get("image_id").map(ids_of).and_then(|v| v.first().copied()) {
        Some(id) => id,
        None => edit::list(db, USER).map_err(err)?.first().map(|r| r.0).ok_or_else(|| ToolError::new("image_id required (a photo id from photos_search)"))?,
    };
    let it = store::item(db, USER, id).map_err(err)?.ok_or_else(|| ToolError::new(format!("No photo {id}.")))?;
    if it.is_video() {
        return Err(ToolError::new("videos cannot be edited"));
    }
    Ok(it)
}

fn image_json(it: &Item, r: &Recipe) -> Value {
    let (w, h) = it.shown_size();
    let (ow, oh) = r.out_size(w.max(1) as u32, h.max(1) as u32);
    let mut v = r.json();
    if let Some(o) = v.as_object_mut() {
        o.insert("image_id".into(), json!(it.id.to_string()));
        o.insert("title".into(), json!(it.name));
        o.insert("width".into(), json!(ow));
        o.insert("height".into(), json!(oh));
        o.insert("original".into(), json!({ "width": w, "height": h }));
    }
    v
}

fn image_list(c: &Ctx, _: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let mut images = Vec::new();
    for (id, at) in edit::list(db, USER).map_err(err)? {
        let Some(it) = store::item(db, USER, id).ok().flatten() else { continue };
        let r = edit::load(db, USER, id).unwrap_or_default();
        let (w, h) = it.shown_size();
        let (ow, oh) = r.out_size(w.max(1) as u32, h.max(1) as u32);
        images.push(json!({ "image_id": id.to_string(), "title": it.name, "width": ow, "height": oh, "updated_at": at }));
    }
    Ok(json!({ "count": images.len(), "images": images }))
}

fn image_get(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let it = image_of(c, p)?;
    let r = edit::load(c.db()?, USER, it.id).unwrap_or_default();
    Ok(image_json(&it, &r))
}

fn image_delete(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    if flag(p, "confirm") != Some(true) {
        return Err(ToolError::new("confirm: true required"));
    }
    let it = image_of(c, p)?;
    edit::save(c.db()?, USER, it.id, &Recipe::default()).map_err(err)?;
    refresh();
    Ok(json!({ "image_id": it.id.to_string(), "deleted": true, "message": "The edit is gone; the photo stays in the library." }))
}

/// A coordinate: pixels or a percentage string of `total`.
fn coord(v: Option<&Value>, total: f32) -> Option<f32> {
    match v? {
        Value::Number(n) => n.as_f64().map(|f| f as f32),
        Value::String(s) => {
            let t = s.trim();
            match t.strip_suffix('%') {
                Some(pc) => pc.trim().parse::<f32>().ok().map(|f| f / 100.0 * total),
                None => t.parse().ok(),
            }
        }
        _ => None,
    }
}

fn ratio_of(v: &Value) -> Option<f32> {
    if let Some(f) = v.as_f64() {
        return Some(f as f32);
    }
    let t = v.as_str()?.trim();
    if let Some((_, r)) = RATIOS.iter().find(|(k, _)| *k == t) {
        return Some(*r);
    }
    let (a, b) = t.split_once(':')?;
    let (a, b): (f32, f32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    (b > 0.0).then(|| a / b)
}

/// One operation on a recipe for a `w` x `h` (shown) photo.
pub fn apply_op(r: &mut Recipe, op: &Value, w: u32, h: u32) -> Result<(), String> {
    let name = op["op"].as_str().unwrap_or("").trim().to_lowercase();
    let amount = |keys: &[&str]| keys.iter().find_map(|k| op.get(*k).and_then(Value::as_f64)).map(|f| f as f32);
    match name.as_str() {
        n if DIAL_ORDER.contains(&n) => {
            let i = DIAL_ORDER.iter().position(|k| *k == n).unwrap_or(0);
            let keys: &[&str] = match n {
                "exposure" => &["exposure", "amount", "value"],
                "blur" => &["radius", "amount", "value"],
                "sharpen" => &["amount", "value", "radius"],
                _ => &["amount", "value"],
            };
            let v = amount(keys).ok_or_else(|| format!("{n}: amount required ({} to {})", DIAL_RANGE[i].0, DIAL_RANGE[i].1))?;
            r.set_dial(n, v);
        }
        "adjust" => {
            let mut any = false;
            for k in DIAL_ORDER {
                if let Some(v) = op.get(k).and_then(Value::as_f64) {
                    r.set_dial(k, v as f32);
                    any = true;
                }
            }
            if !any {
                return Err("adjust: give one or more dials".into());
            }
        }
        "hue_saturation" => {
            let v = amount(&["saturation"]).ok_or("hue_saturation: only saturation is supported")?;
            r.set_dial("saturation", v);
        }
        "rotate" => {
            let angle = amount(&["angle", "degrees"]).unwrap_or(90.0);
            if (angle / 90.0).fract().abs() > 1e-3 {
                return Err("rotate: only quarter turns (90, 180, 270, -90)".into());
            }
            r.turn((angle / 90.0).round() as i32);
        }
        "flip_h" => r.flip(true),
        "flip_v" => r.flip(false),
        "flip" => r.flip(op["direction"].as_str() != Some("vertical")),
        "reset" => *r = Recipe::default(),
        "crop" => {
            let (tw, th) = if r.turns % 2 == 1 { (h, w) } else { (w, h) };
            let cur = r.crop.clamped();
            // The current picture (after the crop so far), in pixels.
            let (cw, ch) = (cur.w * tw as f32, cur.h * th as f32);
            if op.get("angle").and_then(Value::as_f64).is_some_and(|a| a.abs() > 1e-3) {
                return Err("crop: straightening is not available in Lite".into());
            }
            let sub = if let Some(rv) = op.get("ratio") {
                let mut ratio = ratio_of(rv).ok_or("crop: unknown ratio")?;
                if ratio < 0.0 {
                    ratio = w as f32 / h as f32;
                }
                if ratio == 0.0 {
                    return Ok(());
                }
                Crop::centred(ratio, cw.round().max(1.0) as u32, ch.round().max(1.0) as u32)
            } else {
                let x = coord(op.get("x"), cw).unwrap_or(0.0);
                let y = coord(op.get("y"), ch).unwrap_or(0.0);
                let bw = coord(op.get("width"), cw).ok_or("crop: width and height (or ratio) required")?;
                let bh = coord(op.get("height"), ch).ok_or("crop: width and height (or ratio) required")?;
                Crop { x: x / cw, y: y / ch, w: bw / cw, h: bh / ch }.clamped()
            };
            r.crop = Crop { x: cur.x + sub.x * cur.w, y: cur.y + sub.y * cur.h, w: sub.w * cur.w, h: sub.h * cur.h }.clamped();
        }
        "" => return Err("op required".into()),
        other => return Err(format!("{other}: not available in Lite's editor (dials, rotate, flip_h, flip_v, crop, reset)")),
    }
    Ok(())
}

fn image_edit(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let it = image_of(c, p)?;
    let db = c.db()?;
    let ops_list = p["operations"].as_array().filter(|a| !a.is_empty()).ok_or_else(|| ToolError::new("operations required"))?;
    let (w, h) = it.shown_size();
    let mut r = edit::load(db, USER, it.id).unwrap_or_default();
    for op in ops_list {
        apply_op(&mut r, op, w.max(1) as u32, h.max(1) as u32).map_err(ToolError::new)?;
    }
    edit::save(db, USER, it.id, &r).map_err(err)?;
    refresh();
    Ok(image_json(&it, &r))
}

fn image_export(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let it = image_of(c, p)?;
    let db = c.db()?;
    let r = edit::load(db, USER, it.id).unwrap_or_default();
    let png = match s(p, "format").as_deref() {
        Some("png") => true,
        Some("jpeg" | "jpg") => false,
        Some(other) => return Err(ToolError::new(format!("format {other}: png or jpeg"))),
        None => it.ext.eq_ignore_ascii_case("png"),
    };
    let quality = p.get("quality").and_then(Value::as_u64).unwrap_or(90).clamp(1, 100) as u8;
    let src = store::source(db, USER, &c.home, it.id).ok_or_else(|| ToolError::new("the photo's file is missing"))?;
    let img = lite_photos_core::thumbs::decode_for_box(&src, u32::MAX / 4, u32::MAX / 4).ok_or_else(|| ToolError::new("cannot decode the photo"))?;
    let out = edit::render(img.to_rgba8(), &r, 1.0);
    let bytes = edit::encode(&out, png, quality).map_err(err)?;
    let dir = paths::default_folders(&c.home).into_iter().next().unwrap_or_else(|| c.home.join("Pictures"));
    std::fs::create_dir_all(&dir).map_err(|e| ToolError::new(e.to_string()))?;
    let name = match s(p, "name") {
        Some(n) => {
            let stem = Path::new(&n).file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or(n.clone());
            format!("{stem}.{}", if png { "png" } else { "jpg" })
        }
        None => edit::copy_name(&it.name, png),
    };
    let to = ops::unique_path(&dir, &name);
    std::fs::write(&to, bytes).map_err(|e| ToolError::new(e.to_string()))?;
    lite_core::bus::send(APP, "scan");
    Ok(json!({ "image_id": it.id.to_string(), "path": paths::home_relative(&c.home, &to).unwrap_or_else(|| to.display().to_string()), "width": out.width(), "height": out.height() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_from_params() {
        let f = filter_of(&json!({ "place": "Roma", "from": "2026-06-21", "to": "2026-09-22", "ids": [1, "2"] }));
        assert_eq!(f.place.as_deref(), Some("Roma"));
        assert_eq!(f.ids.as_deref(), Some("1,2"));
        assert_eq!(describe(&f), "in Roma, from 2026-06-21 to 2026-09-22");
        assert_eq!(describe(&Filter::default()), "all photos");
    }

    #[test]
    fn operations_change_the_recipe() {
        let mut r = Recipe::default();
        apply_op(&mut r, &json!({ "op": "brightness", "amount": 30 }), 400, 300).unwrap();
        apply_op(&mut r, &json!({ "op": "rotate", "angle": 90 }), 400, 300).unwrap();
        apply_op(&mut r, &json!({ "op": "crop", "ratio": "1:1" }), 400, 300).unwrap();
        assert_eq!(r.dial("brightness"), 30.0);
        assert_eq!(r.turns, 1);
        assert_eq!(r.out_size(400, 300), (300, 300));
        apply_op(&mut r, &json!({ "op": "crop", "x": 0, "y": 0, "width": "50%", "height": "50%" }), 400, 300).unwrap();
        assert_eq!(r.out_size(400, 300), (150, 150));
        assert!(apply_op(&mut r, &json!({ "op": "text", "text": "hi" }), 400, 300).is_err());
        assert!(apply_op(&mut r, &json!({ "op": "rotate", "angle": 45 }), 400, 300).is_err());
        apply_op(&mut r, &json!({ "op": "reset" }), 400, 300).unwrap();
        assert!(r.is_identity());
    }
}
