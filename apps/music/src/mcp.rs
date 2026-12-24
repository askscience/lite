//! `lite-music --mcp`: Music's tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Ported from LiteAura's agent tools
//! (`plugins/music/src/tools`): same names, parameters and results, on the
//! store the window uses (`~/.local/share/lite/music/music.db`).
//!
//! In LiteAura playback happened in the window, so the playback tools
//! returned what to play. Here the player is its own process
//! (`lite-music --player`, `proto.rs`): `music_play`, `music_queue`,
//! `music_control`, `music_stop` and `music_radio_play` send it commands
//! (starting it when needed), and `music_now_playing` reads the state it
//! publishes. The network tools (radio, Discover, MusicBrainz) run the core's
//! async clients on a small current-thread runtime.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lite_compat::Db;
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_music_core::discover::{self, Query, Source};
use lite_music_core::library::{self, AlbumFilter, Track, TrackFilter};
use lite_music_core::radio_browser::{self, RadioBrowserClient, Station, StationQuery};
use lite_music_core::store::{self, StationInfo};
use lite_music_core::{enrich, paths, tags};
use lite_ui::pinned;
use serde_json::{json, Value};

use crate::proto::{self, PlayerState};
use crate::{model, APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");
/// The most track ids a playback result carries.
const MAX_QUEUE: usize = 1000;
/// Tracks described to the model in a result (the rest are only counted).
const BRIEF: usize = 12;
/// Discover results described to the model.
const MAX_RESULTS: usize = 20;
/// The params that name a selection (`music_play`'s).
const SELECTION_KEYS: [&str; 12] = ["track_ids", "discover_ids", "playlist", "album", "artist", "genre", "folder", "favorites", "view", "query", "path", "paths"];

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
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Music");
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

/* ── the player ──────────────────────────────────────────────── */

/// The player's state when it runs (asking it to publish again), else `None`.
fn player() -> Option<PlayerState> {
    if !lite_core::bus::send(proto::PLAYER, "state") {
        return None;
    }
    PlayerState::read()
}

/// LiteAura's now-playing JSON from the player's state.
fn now_json(ps: Option<&PlayerState>) -> Value {
    let Some(ps) = ps.filter(|p| !p.kind.is_empty()) else {
        return json!({ "kind": "none", "playing": false, "state": "stopped" });
    };
    let kind = if ps.kind == "station" { "station" } else { "track" };
    let round = |x: f64| (x * 10.0).round() / 10.0;
    let mut v = json!({
        "kind": kind,
        "playing": ps.playing(),
        "state": ps.state,
        "track_id": ps.track_id,
        "title": ps.title,
        "artist": ps.artist,
        "album": ps.album,
        "station": ps.station,
        "stationuuid": ps.stationuuid,
        "position_s": round(ps.position_now()),
        "duration_s": if ps.duration > 0.0 { json!(round(ps.duration)) } else { Value::Null },
        "volume": ps.volume,
        "muted": ps.muted,
        "shuffle": ps.shuffle,
        "repeat": if ps.repeat.is_empty() { "off" } else { ps.repeat.as_str() },
        "queue_length": ps.length,
        "queue_index": ps.index,
        "favorite": ps.favorite,
    });
    if !ps.stream_title.is_empty() {
        v["stream_title"] = json!(ps.stream_title);
    }
    if !ps.error.is_empty() {
        v["error"] = json!(ps.error);
    }
    v
}

/// The library track the player is on, if any.
fn current_track() -> Option<String> {
    let ps = player()?;
    (ps.kind == "track" && !ps.track_id.is_empty()).then_some(ps.track_id)
}

/// The player reads its current track again when `ids` has it (a favourite,
/// new tags). Never starts the player.
fn refresh_player_if(ids: &[String]) {
    if let Some(ps) = PlayerState::read() {
        if ids.contains(&ps.track_id) {
            lite_core::bus::send(proto::PLAYER, "refresh");
        }
    }
}

/* ── params ──────────────────────────────────────────────────── */

/// `["a","b"]` or `"a,b"` → ids.
fn ids_param(p: &Value, key: &str) -> Vec<String> {
    p.param_str_list(key).unwrap_or_default()
}

/// A non-empty string param, trimmed.
fn s(p: &Value, key: &str) -> Option<String> {
    p.param_str(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn brief(tracks: &[Track]) -> Vec<Value> {
    tracks.iter().take(BRIEF).map(Track::brief).collect()
}

fn has_selection(p: &Value) -> bool {
    SELECTION_KEYS.iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null()))
}

/// Keeps only `keys` of each object in a JSON list, at most `n` of them.
fn pick(v: &Value, keys: &[&str], n: usize) -> Vec<Value> {
    v.as_array()
        .map(|a| a.iter().take(n).map(|x| Value::Object(keys.iter().map(|k| (k.to_string(), x[*k].clone())).collect())).collect())
        .unwrap_or_default()
}

/* ── selections ──────────────────────────────────────────────── */

/// The tracks a request names, and words for what they are.
struct Selection {
    tracks: Vec<Track>,
    label: String,
}

fn ci_eq(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// What to play from the params, in this order: `track_ids`, `playlist`,
/// `album` (with `artist`), `artist`, `genre`, `folder`, `favorites`, `view`
/// (`recent`, `top`, `added`), `query`. Names match loosely (case, part of
/// the name). With nothing named: the whole library.
fn select(db: &Db, home: &Path, p: &Value) -> Result<Selection, ToolError> {
    let all = |f: TrackFilter| library::tracks(db, USER, &TrackFilter { limit: Some(5000), ..f });
    let ids = ids_param(p, "track_ids");
    if !ids.is_empty() {
        let tracks = all(TrackFilter { ids: Some(ids.join(",")), ..Default::default() })?;
        return Ok(Selection { label: format!("{} tracks", tracks.len()), tracks });
    }
    if let Some(name) = s(p, "playlist") {
        let (id, pname) = store::find_playlist(db, USER, &name)?.ok_or_else(|| ToolError::new(format!("No playlist called \"{name}\". Use music_playlists to list them.")))?;
        let tracks = store::playlist_tracks(db, USER, &id)?;
        return Ok(Selection { tracks, label: format!("playlist {pname}") });
    }
    let artist = s(p, "artist");
    if let Some(album) = s(p, "album") {
        let found = library::albums(db, USER, &AlbumFilter { q: Some(album.clone()), limit: Some(200), ..Default::default() })?;
        let list = found.as_array().cloned().unwrap_or_default();
        let artist_ok = |a: &Value| artist.as_deref().is_none_or(|want| a["artist"].as_str().is_some_and(|x| x.to_lowercase().contains(&want.to_lowercase())));
        let chosen = list
            .iter()
            .filter(|a| artist_ok(a))
            .find(|a| a["name"].as_str().is_some_and(|n| ci_eq(n, &album)))
            .or_else(|| list.iter().find(|a| artist_ok(a)))
            .ok_or_else(|| ToolError::new(format!("No album matching \"{album}\" in the library.")))?;
        let name = chosen["name"].as_str().unwrap_or("").to_string();
        let by = chosen["artist"].as_str().unwrap_or("").to_string();
        let tracks = library::album_tracks(db, USER, &name, Some(&by))?;
        return Ok(Selection { tracks, label: if by.is_empty() { name } else { format!("{name} by {by}") } });
    }
    if let Some(a) = artist {
        let list = library::artists(db, USER, Some(&a))?;
        let list = list.as_array().cloned().unwrap_or_default();
        let chosen = list.iter().find(|x| x["name"].as_str().is_some_and(|n| ci_eq(n, &a))).or_else(|| list.first());
        let tracks = match chosen.and_then(|x| x["name"].as_str()) {
            Some(name) => all(TrackFilter { artist: Some(name.to_string()), ..Default::default() }),
            // Not an album artist: a track artist ("featuring") then.
            None => all(TrackFilter { q: Some(a.clone()), ..Default::default() }),
        }?;
        if tracks.is_empty() {
            return Err(ToolError::new(format!("No music by \"{a}\" in the library.")));
        }
        let name = chosen.and_then(|x| x["name"].as_str()).unwrap_or(&a).to_string();
        return Ok(Selection { tracks, label: name });
    }
    if let Some(g) = s(p, "genre") {
        let list = library::genres(db, USER)?;
        let list = list.as_array().cloned().unwrap_or_default();
        let want = g.to_lowercase();
        let name = list
            .iter()
            .find(|x| x["name"].as_str().is_some_and(|n| ci_eq(n, &g)))
            .or_else(|| list.iter().find(|x| x["name"].as_str().is_some_and(|n| n.to_lowercase().contains(&want))))
            .and_then(|x| x["name"].as_str().map(str::to_string))
            .ok_or_else(|| ToolError::new(format!("No {g} music in the library.")))?;
        let tracks = all(TrackFilter { genre: Some(name.clone()), ..Default::default() })?;
        return Ok(Selection { tracks, label: name });
    }
    if let Some(f) = s(p, "folder") {
        let dir = paths::resolve_folder(home, &f)?;
        let tracks = library::tracks_under(db, USER, &dir)?;
        return Ok(Selection { tracks, label: paths::display_folder(home, &dir) });
    }
    if p.param_bool("favorites") == Some(true) {
        let tracks = all(TrackFilter { favorites: Some(true), ..Default::default() })?;
        return Ok(Selection { tracks, label: "favourites".into() });
    }
    match p.param_str("view").as_deref() {
        Some("recent") => return Ok(Selection { tracks: library::recent(db, USER, 100)?, label: "recently played".into() }),
        Some("top") => {
            let tracks = library::tracks(db, USER, &TrackFilter { sort: Some("plays".into()), limit: Some(100), ..Default::default() })?.into_iter().filter(|t| t.play_count > 0).collect();
            return Ok(Selection { tracks, label: "most played".into() });
        }
        Some("added") => {
            let tracks = library::tracks(db, USER, &TrackFilter { sort: Some("added".into()), limit: Some(100), ..Default::default() })?;
            return Ok(Selection { tracks, label: "recently added".into() });
        }
        _ => {}
    }
    if let Some(q) = s(p, "query") {
        let tracks = all(TrackFilter { q: Some(q.clone()), ..Default::default() })?;
        return Ok(Selection { tracks, label: format!("\"{q}\"") });
    }
    Ok(Selection { tracks: all(TrackFilter::default())?, label: "the whole library".into() })
}

/// `path` / `paths`: files or folders on disk (home-relative, `~/...` or
/// absolute in the home, on removable media or in a library folder),
/// indexed on the spot when needed. `None` when the params name no path.
fn select_paths(db: &Db, home: &Path, p: &Value) -> Option<Result<Selection, ToolError>> {
    let mut raw = ids_param(p, "paths");
    if let Some(one) = s(p, "path") {
        raw.insert(0, one);
    }
    if raw.is_empty() {
        return None;
    }
    let label = match raw.as_slice() {
        [one] => Path::new(one).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| one.clone()),
        many => format!("{} files", many.len()),
    };
    Some(library::open_paths_blocking(db, USER, home, &raw).map(|o| Selection { tracks: o.tracks, label }).map_err(ToolError::from))
}

/// `discover_ids`: results of `music_discover` (tracks, or whole Archive
/// items, Audius playlists, Jamendo albums), stored as playable rows.
fn select_discover(ctx: &Ctx, db: &Db, p: &Value) -> Option<Result<Selection, ToolError>> {
    let ids = ids_param(p, "discover_ids");
    if ids.is_empty() {
        return None;
    }
    if let Some(bad) = ids.iter().find(|id| discover::parse_id(id).is_none()) {
        return Some(Err(ToolError::new(format!("not a discover id: {bad}"))));
    }
    let found = match ctx.block_on(discover::resolve(db, USER, &ids)) {
        Ok(Ok(f)) => f,
        Ok(Err(e)) => return Some(Err(e.into())),
        Err(e) => return Some(Err(e)),
    };
    Some(discover::store_tracks(db, USER, &found).map_err(ToolError::from).map(|tracks| {
        let label = match tracks.as_slice() {
            [one] => format!("{} by {}", one.title, one.artist),
            _ => tracks.first().map(|t| if t.album.is_empty() { format!("{} streamed tracks", tracks.len()) } else { t.album.clone() }).unwrap_or_else(|| "streamed tracks".into()),
        };
        Selection { tracks, label }
    }))
}

/// [`select_discover`] or [`select_paths`] when the params name streamed
/// results or a path, else [`select`].
fn select_any(ctx: &Ctx, p: &Value) -> Result<Selection, ToolError> {
    let db = ctx.db()?;
    if let Some(r) = select_discover(ctx, db, p) {
        return r;
    }
    match select_paths(db, &ctx.home, p) {
        Some(r) => r,
        None => select(db, &ctx.home, p),
    }
}

/* ── playback ────────────────────────────────────────────────── */

fn play(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let sel = select_any(ctx, p)?;
    if sel.tracks.is_empty() {
        return Err(ToolError::new(format!("Nothing to play for {}. The library may be empty: music_library shows the folders and can scan them.", sel.label)));
    }
    let shuffle = p.param_bool("shuffle").unwrap_or(false);
    let ids: Vec<&str> = sel.tracks.iter().take(MAX_QUEUE).map(|t| t.id.as_str()).collect();
    let start = (p.param_u32("start").unwrap_or(0) as usize).min(ids.len() - 1);
    let mut load = json!({ "tracks": ids, "shuffle": shuffle, "play": true });
    // Shuffle without a start begins anywhere (the player picks).
    if !shuffle || p.get("start").is_some_and(|v| !v.is_null()) {
        load["start"] = json!(start);
    }
    proto::send_json("load", &load);
    let mut v = json!({ "label": sel.label, "count": sel.tracks.len(), "track_ids": ids, "start": start, "shuffle": shuffle, "tracks": brief(&sel.tracks) });
    // For who shows it: whose it is and its cover.
    let first = &sel.tracks[start];
    if s(p, "album").is_some() && !first.artist.is_empty() {
        v["artist"] = json!(first.artist);
    }
    if let Some(f) = lite_music_core::covers::find(&paths::covers_dir(&ctx.home), &first.cover) {
        v["cover"] = json!(f);
    }
    Ok(v)
}

fn queue(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    if !has_selection(p) {
        return Err(ToolError::new("Say what to add: track_ids, discover_ids, an album, an artist, a playlist or a query."));
    }
    let sel = select_any(ctx, p)?;
    if sel.tracks.is_empty() {
        return Err(ToolError::new(format!("Nothing found for {}.", sel.label)));
    }
    let position = if p.param_str("position").as_deref() == Some("next") { "next" } else { "end" };
    let ids: Vec<&str> = sel.tracks.iter().take(MAX_QUEUE).map(|t| t.id.as_str()).collect();
    proto::send_json("enqueue", &json!({ "tracks": ids, "position": position }));
    Ok(json!({ "label": sel.label, "count": ids.len(), "track_ids": ids, "position": position, "tracks": brief(&sel.tracks) }))
}

const COMMANDS: [&str; 11] = ["pause", "resume", "toggle", "next", "previous", "seek", "volume", "mute", "unmute", "shuffle", "repeat"];

fn control(_: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let command = p.param_str("command").map(|c| c.trim().to_lowercase());
    let Some(command) = command.filter(|c| COMMANDS.contains(&c.as_str())) else {
        return Err(ToolError::new(format!("command must be one of: {}", COMMANDS.join(", "))));
    };
    let value = p.get("value").cloned().unwrap_or(Value::Null);
    let (value, cmd) = match command.as_str() {
        "repeat" => {
            let v = value.as_str().unwrap_or(if value.as_bool() == Some(true) { "all" } else { "off" }).trim().to_lowercase();
            if !["off", "all", "one"].contains(&v.as_str()) {
                return Err(ToolError::new("repeat takes \"off\", \"all\" or \"one\"."));
            }
            (json!(v), format!("repeat {v}"))
        }
        "shuffle" => {
            let on = value.as_bool().unwrap_or(value.as_str() != Some("false") && value.as_str() != Some("off"));
            (json!(on), format!("shuffle {}", if on { "on" } else { "off" }))
        }
        "volume" | "seek" => {
            let arg = match &value {
                Value::Number(n) => n.to_string(),
                Value::String(s) if s.trim().trim_start_matches(['+', '-']).parse::<f64>().is_ok() => s.trim().to_string(),
                _ => return Err(ToolError::new(format!("{command} needs a number value."))),
            };
            (value, format!("{command} {arg}"))
        }
        _ => (Value::Null, command.clone()),
    };
    let running = lite_core::bus::send(proto::PLAYER, "state");
    let was = if running { PlayerState::read() } else { None };
    let mut out = json!({ "command": command, "value": value, "was": now_json(was.as_ref()) });
    // With no player, there is nothing to pause, seek or skip: only the
    // commands that start playback or change a setting start it.
    if !running && matches!(command.as_str(), "pause" | "seek" | "next" | "previous") {
        out["note"] = json!("Nothing is playing.");
    } else {
        proto::send(&cmd);
    }
    Ok(out)
}

fn stop(_: &Ctx, _: &Value) -> Result<Value, ToolError> {
    // Not running: nothing plays, and stopping must not start it.
    lite_core::bus::send(proto::PLAYER, "stop");
    Ok(json!({ "stopped": true }))
}

fn now_playing(_: &Ctx, _: &Value) -> Result<Value, ToolError> {
    Ok(now_json(player().as_ref()))
}

/* ── the library ─────────────────────────────────────────────── */

fn search(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let q = s(p, "query").ok_or_else(|| ToolError::new("query required"))?;
    let limit = p.param_u32("limit").unwrap_or(20).clamp(1, 100) as i64;
    let db = ctx.db()?;
    let tracks = library::tracks(db, USER, &TrackFilter { q: Some(q.clone()), limit: Some(limit), sort: Some("title".into()), ..Default::default() })?;
    let albums = library::albums(db, USER, &AlbumFilter { q: Some(q.clone()), limit: Some(10), ..Default::default() })?;
    let artists = library::artists(db, USER, Some(&q))?;
    Ok(json!({
        "query": q,
        "tracks": tracks.iter().map(Track::brief).collect::<Vec<_>>(),
        "albums": pick(&albums, &["name", "artist", "year", "tracks"], 10),
        "artists": pick(&artists, &["name", "albums", "tracks"], 10),
    }))
}

fn browse(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let home = &ctx.home;
    let limit = p.param_u32("limit").unwrap_or(50).clamp(1, 500) as usize;
    let view = p.param_str("view").unwrap_or_else(|| "summary".into());
    let items: Vec<Value> = match view.as_str() {
        "artists" => pick(&library::artists(db, USER, None)?, &["name", "albums", "tracks"], limit),
        "albums" => pick(&library::albums(db, USER, &AlbumFilter { artist: s(p, "artist"), genre: s(p, "genre"), ..Default::default() })?, &["name", "artist", "year", "tracks"], limit),
        "genres" => pick(&library::genres(db, USER)?, &["name", "tracks", "albums"], limit),
        "folders" => {
            let folder = match s(p, "folder") {
                Some(f) => Some(paths::resolve_folder(home, &f)?.to_string_lossy().into_owned()),
                None => None,
            };
            let v = library::folder_view(db, USER, home, folder.as_deref())?;
            let mut items: Vec<Value> = v["folders"].as_array().map(|a| a.iter().map(|f| json!({ "folder": f["path"], "name": f["name"], "tracks": f["tracks"] })).collect()).unwrap_or_default();
            items.extend(v["tracks"].as_array().cloned().unwrap_or_default().into_iter().map(|t| json!({ "id": t["id"], "title": t["title"], "artist": t["artist"], "album": t["album"] })));
            items.into_iter().take(limit).collect()
        }
        "songs" | "favorites" | "recent" | "top" | "added" => {
            let tracks = if view == "recent" {
                library::recent(db, USER, limit as i64)?
            } else {
                let mut f = TrackFilter { limit: Some(limit as i64), ..Default::default() };
                match view.as_str() {
                    "favorites" => f.favorites = Some(true),
                    "top" => f.sort = Some("plays".into()),
                    "added" => f.sort = Some("added".into()),
                    _ => {
                        f.artist = s(p, "artist");
                        f.album = s(p, "album");
                        f.genre = s(p, "genre");
                    }
                }
                library::tracks(db, USER, &f)?
            };
            tracks.iter().map(Track::brief).collect()
        }
        _ => {
            let summary = library::summary(db, USER)?;
            let folders = library::folders_json(db, USER, home);
            return Ok(json!({ "view": "summary", "count": summary["tracks"], "summary": summary, "folders": folders["folders"] }));
        }
    };
    Ok(json!({ "view": view, "count": items.len(), "items": items }))
}

fn favorite(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let mut ids = ids_param(p, "track_ids");
    if ids.is_empty() {
        ids.extend(s(p, "track_id"));
    }
    if ids.is_empty() {
        ids.extend(current_track());
    }
    if ids.is_empty() {
        return Err(ToolError::new("No track is playing. Pass track_ids from music_search."));
    }
    let on = p.param_bool("on").unwrap_or(true);
    let n = store::set_favorite(ctx.db()?, USER, &ids, on)?;
    refresh();
    refresh_player_if(&ids);
    Ok(json!({ "changed": n, "favorite": on, "track_ids": ids }))
}

fn playlists(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    if let Some(name) = s(p, "playlist") {
        let (id, pname) = store::find_playlist(db, USER, &name)?.ok_or_else(|| ToolError::new(format!("No playlist called \"{name}\".")))?;
        let tracks = store::playlist_tracks(db, USER, &id)?;
        return Ok(json!({ "id": id, "name": pname, "count": tracks.len(), "tracks": tracks.iter().take(200).map(Track::brief).collect::<Vec<_>>() }));
    }
    let list = pick(&store::playlists(db, USER)?, &["id", "name", "tracks"], usize::MAX);
    Ok(json!({ "count": list.len(), "playlists": list }))
}

fn playlist_create(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let name = s(p, "name").ok_or_else(|| ToolError::new("name required"))?;
    let ids: Vec<String> = if has_selection(p) { select_any(ctx, p)?.tracks.into_iter().map(|t| t.id).collect() } else { Vec::new() };
    let db = ctx.db()?;
    let id = store::create_playlist(db, USER, &name, &ids)?;
    let count = store::playlist_track_ids(db, &id)?.len();
    refresh();
    Ok(json!({ "id": id, "name": name, "count": count }))
}

fn playlist_edit(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let which = s(p, "playlist").ok_or_else(|| ToolError::new("playlist required"))?;
    let (id, name) = store::find_playlist(db, USER, &which)?.ok_or_else(|| ToolError::new(format!("No playlist called \"{which}\".")))?;
    let op = p.param_str("op").unwrap_or_default();
    let positions: Vec<usize> = p.get("positions").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_u64().map(|n| n as usize)).collect()).unwrap_or_default();
    let mut data = json!({ "id": id, "name": name, "op": op });
    match op.as_str() {
        "rename" => {
            let new = s(p, "name").ok_or_else(|| ToolError::new("name required to rename"))?;
            store::rename_playlist(db, USER, &id, &new)?;
            data["name"] = json!(new);
        }
        "add" => {
            // The selection must not be read as this playlist itself.
            let mut sel = p.clone();
            if let Some(o) = sel.as_object_mut() {
                o.remove("playlist");
            }
            let ids: Vec<String> = select_any(ctx, &sel)?.tracks.into_iter().map(|t| t.id).collect();
            data["added"] = json!(store::add_to_playlist(db, USER, &id, &ids, p.param_u32("position").map(|n| n as usize))?);
        }
        "remove" => data["removed"] = json!(store::remove_from_playlist(db, USER, &id, &positions, &ids_param(p, "track_ids"))?),
        "move" => {
            let (Some(from), Some(to)) = (p.param_u32("from"), p.param_u32("to")) else {
                return Err(ToolError::new("from and to required to move"));
            };
            store::move_in_playlist(db, USER, &id, from as usize, to as usize)?;
        }
        "delete" => store::delete_playlist(db, USER, &id)?,
        _ => return Err(ToolError::new("op must be rename, add, remove, move or delete")),
    }
    if op != "delete" {
        data["count"] = json!(store::playlist_track_ids(db, &id)?.len());
    }
    refresh();
    Ok(data)
}

fn library_tool(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let home = &ctx.home;
    let mut changed = false;
    if let Some(on) = p.param_bool("online_lookup") {
        library::set_setting(db, USER, "online_lookup", if on { "1" } else { "0" })?;
        changed = true;
    }
    let add = ids_param(p, "add_folders");
    let remove = ids_param(p, "remove_folders");
    let mut folders_changed = false;
    if !add.is_empty() || !remove.is_empty() {
        let mut list: Vec<String> = library::folders(db, USER, home).iter().map(|f| f.to_string_lossy().into_owned()).collect();
        for a in &add {
            let path = paths::resolve_folder(home, a)?.to_string_lossy().into_owned();
            if !list.contains(&path) {
                list.push(path);
            }
        }
        let gone: Vec<PathBuf> = remove.iter().filter_map(|r| paths::resolve_folder(home, r).ok()).collect();
        list.retain(|f| !gone.iter().any(|g| Path::new(f) == g));
        library::set_folders(db, USER, home, &list)?;
        folders_changed = true;
    }
    let full = p.param_bool("full") == Some(true);
    let want_scan = folders_changed || full || p.param_bool("scan") == Some(true);
    let mut started = false;
    let mut scan = json!(library::scan_status(USER));
    let mut scanned = Value::Null;
    if want_scan {
        // The window's indexer scans when it runs; else scan here, now.
        let msg = if folders_changed { "roots" } else if full { "scan full" } else { "scan" };
        if lite_core::bus::send(APP, msg) {
            started = true;
            scan = json!({ "running": true, "by": "window" });
        } else if library::begin_scan(USER) {
            let rep = library::scan_paced(db, USER, home, full, &mut |_| {})?;
            scanned = json!(rep);
            scan = json!(library::scan_status(USER));
            changed = true;
        }
    }
    if changed || folders_changed {
        refresh();
    }
    let folders = library::folders_json(db, USER, home);
    let mut out = json!({
        "summary": library::summary(db, USER)?,
        "folders": folders["folders"],
        "online_lookup": folders["online_lookup"],
        "scan": scan,
        "scan_started": started,
    });
    if !scanned.is_null() {
        out["scanned"] = scanned;
    }
    Ok(out)
}

fn lookup(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let mut ids = ids_param(p, "track_ids");
    if let Some(album) = s(p, "album") {
        let sel = select(db, &ctx.home, &json!({ "album": album, "artist": p.get("artist") }))?;
        ids.extend(sel.tracks.into_iter().map(|t| t.id));
    }
    if ids.is_empty() {
        ids.extend(current_track());
    }
    if ids.is_empty() {
        return Err(ToolError::new("Say which tracks or album to look up."));
    }
    let rep = ctx.block_on(enrich::lookup_tracks(db, USER, &ctx.home, &ids))??;
    if rep.busy {
        return Err(ToolError::new("A lookup is already running; try again in a minute."));
    }
    let tracks = library::tracks(db, USER, &TrackFilter { ids: Some(ids.join(",")), ..Default::default() })?;
    let list: Vec<Value> = tracks
        .iter()
        .map(|t| {
            let mut b = t.brief();
            b["has_cover"] = json!(!t.cover.is_empty());
            b["found_differs"] = t.found.clone().unwrap_or(Value::Null);
            b
        })
        .collect();
    refresh();
    refresh_player_if(&ids);
    Ok(json!({ "report": rep, "tracks": list }))
}

fn write_tags(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let home = &ctx.home;
    let id = s(p, "track_id").or_else(current_track).ok_or_else(|| ToolError::new("track_id required"))?;
    let t = library::track(db, USER, &id)?.ok_or_else(|| ToolError::new("track not found"))?;
    let path = PathBuf::from(&t.path);
    if t.is_stream() || !paths::folder_allowed(home, &path) {
        return Err(ToolError::new("track not found"));
    }
    let text = |k: &str| p.param_str(k);
    let mut edits = tags::TagEdits {
        title: text("title"),
        artist: text("artist"),
        album: text("album"),
        album_artist: text("album_artist"),
        genre: text("genre"),
        year: p.param_i64("year"),
        track_no: p.param_i64("track_no"),
        disc_no: p.param_i64("disc_no"),
        ..Default::default()
    };
    if p.param_bool("apply_found") == Some(true) {
        if let Some(found) = &t.found {
            let f = |k: &str| found.get(k).and_then(Value::as_str).map(str::to_string);
            edits.title = edits.title.or(f("title"));
            edits.artist = edits.artist.or(f("artist"));
            edits.album = edits.album.or(f("album"));
            edits.year = edits.year.or(found.get("year").and_then(Value::as_i64));
        }
    }
    if edits.is_empty() {
        return Err(ToolError::new("nothing to write"));
    }
    tags::write_tags(&path, &edits).map_err(|e| ToolError::new(format!("could not write the tags: {e}")))?;
    library::reread_blocking(db, USER, home, &t.id)?;
    let t = library::track(db, USER, &t.id)?.ok_or_else(|| ToolError::new("track not found"))?;
    refresh();
    refresh_player_if(std::slice::from_ref(&t.id));
    Ok(t.brief())
}

/* ── Discover ────────────────────────────────────────────────── */

/// The source a request names, or the one that fits it: an Archive
/// collection or "live" means the Archive, otherwise Audius.
fn pick_source(p: &Value) -> Result<Source, ToolError> {
    if let Some(src) = s(p, "source") {
        return Source::parse(&src).ok_or_else(|| ToolError::new(format!("Unknown source \"{src}\": use audius, archive or jamendo.")));
    }
    if s(p, "collection").is_some() || p.param_str("view").as_deref() == Some("live") || p.param_str("id").is_some_and(|id| id.starts_with("archive:")) {
        return Ok(Source::Archive);
    }
    Ok(Source::Audius)
}

/// The query a request describes.
fn query_of(p: &Value, lang: &str) -> Query {
    let mut view = p.param_str("view").unwrap_or_default().to_lowercase();
    let mut collection = s(p, "collection").map(|c| c.to_lowercase());
    if view == "live" {
        collection = Some("live".into());
        view = "collection".into();
    }
    Query {
        view,
        query: p.param_str("query").unwrap_or_default().chars().take(200).collect(),
        genre: p.param_str("genre").as_deref().and_then(discover::genre_id),
        mood: p.param_str("mood").as_deref().and_then(discover::mood_id),
        collection: collection.filter(|c| discover::COLLECTIONS.contains(&c.as_str())),
        lang: lang.to_string(),
        limit: p.param_u32("limit").unwrap_or(15) as usize,
        offset: 0,
    }
}

fn discover_tool(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let source = pick_source(p)?;
    if discover::usable(db, USER, source).is_err() {
        return Err(ToolError::new("Jamendo is not set up: it needs the user's own Jamendo client ID, which they can enter in the Music settings (Discover). Use source audius or archive meanwhile."));
    }
    let sources: Vec<&str> = discover::sources(db, USER).iter().map(|s| s.key()).collect();
    // A collection's tracks.
    if let Some(id) = s(p, "id") {
        if discover::parse_id(&id).is_none() {
            return Err(ToolError::new(format!("not a discover id: {id}")));
        }
        let (info, tracks) = ctx.block_on(discover::collection(db, USER, &id))??;
        return Ok(json!({
            "source": info.source,
            "source_name": source.name(),
            "collection": discover::brief_collection(&info),
            "tracks": tracks.iter().take(60).map(discover::brief_track).collect::<Vec<_>>(),
            "count": tracks.len(),
            "hint": "Play the whole collection with music_play { discover_ids: [collection id] }, or single tracks by their ids.",
        }));
    }
    let q = query_of(p, lite_ui::i18n::language());
    let page = ctx.block_on(discover::browse(db, USER, source, &q))?.map_err(|e| ToolError::new(format!("{} did not answer: {e}", source.name())))?;
    let mut data = json!({
        "source": source.key(),
        "source_name": source.name(),
        "tracks": page.tracks.iter().take(MAX_RESULTS).map(discover::brief_track).collect::<Vec<_>>(),
        "collections": page.collections.iter().take(MAX_RESULTS).map(discover::brief_collection).collect::<Vec<_>>(),
        "available_sources": sources,
    });
    if !sources.contains(&"jamendo") {
        data["jamendo"] = json!("not set up (the user can add their own Jamendo client ID in the Music settings)");
    }
    if page.tracks.is_empty() && page.collections.is_empty() {
        data["hint"] = json!("Nothing found: try fewer words, another genre or another source.");
    }
    Ok(data)
}

fn download(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let id = match s(p, "id") {
        Some(id) => id,
        None => player().map(|ps| ps.track_id).filter(|id| !id.is_empty()).ok_or_else(|| ToolError::new("Say which track: an id from music_discover."))?,
    };
    let done = ctx.block_on(discover::download(db, USER, &ctx.home, &id))??;
    refresh();
    Ok(json!({
        "path": paths::display_folder(&ctx.home, &done.path),
        "track": done.track.brief(),
        "track_id": done.track.id,
        "tags_written": done.tagged,
    }))
}

/* ── radio ───────────────────────────────────────────────────── */

/// Compact per-station JSON the model sees.
fn station_json(s: &Station) -> Value {
    json!({
        "stationuuid": s.stationuuid,
        "name": s.name,
        "country": s.country,
        "language": s.language,
        "tags": s.tags,
        "codec": s.codec,
        "bitrate": s.bitrate,
        "votes": s.votes,
    })
}

/// Stations the window would list: playable and not adult.
fn playable(list: Vec<Station>) -> Vec<Station> {
    list.into_iter().filter(|s| !radio_browser::is_adult(s) && !s.url_resolved.is_empty()).collect()
}

fn radio_search(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let (query, tag, country, language) = (s(p, "query"), s(p, "tag"), s(p, "country"), s(p, "language"));
    let q = StationQuery {
        name: query.as_deref(),
        tag: tag.as_deref(),
        country: country.as_deref(),
        language: language.as_deref(),
        limit: p.param_u32("limit").unwrap_or(10),
        ..Default::default()
    };
    let stations = playable(ctx.block_on(RadioBrowserClient::new().search(&q))??);
    let list: Vec<Value> = stations.iter().map(station_json).collect();
    Ok(json!({ "stations": list, "count": list.len() }))
}

fn radio_play(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    // One of the user's favourites, by name: what the store keeps plays even
    // when Radio Browser does not answer.
    let mut saved: Option<StationInfo> = None;
    if let Some(name) = s(p, "favorite") {
        let favs = store::stations(db, USER, "favorites", 500)?;
        let want = name.to_lowercase();
        let row = favs
            .as_array()
            .and_then(|a| a.iter().find(|s| s["name"].as_str().is_some_and(|n| n.to_lowercase().contains(&want))).cloned())
            .ok_or_else(|| ToolError::new(format!("No favourite station called \"{name}\". music_radio_stations lists them.")))?;
        let text = |k: &str| row[k].as_str().unwrap_or("").to_string();
        saved = Some(StationInfo {
            stationuuid: text("stationuuid"),
            name: text("name"),
            stream_url: text("url_resolved"),
            favicon: text("favicon"),
            tags: text("tags"),
            country: text("country"),
            codec: text("codec"),
            bitrate: row["bitrate"].as_i64().unwrap_or(0),
        });
    }
    let uuid = saved.as_ref().map(|s| s.stationuuid.clone()).or_else(|| s(p, "stationuuid"));
    let (query, tag) = (s(p, "query"), s(p, "tag"));
    if uuid.is_none() && query.is_none() && tag.is_none() {
        return Err(ToolError::new("Give a station name or a genre, for example query \"BBC\" or tag \"jazz\"."));
    }
    let client = RadioBrowserClient::new();
    let mut info = if let Some(uuid) = uuid {
        match ctx.block_on(client.by_uuid(&uuid))? {
            Ok(Some(st)) => crate::net::station_info(&st),
            Ok(None) => saved.clone().ok_or_else(|| ToolError::new("Station not found"))?,
            Err(e) => saved.clone().ok_or_else(|| ToolError::new(e.to_string()))?,
        }
    } else {
        let q = StationQuery { name: query.as_deref(), tag: tag.as_deref(), limit: 5, ..Default::default() };
        let found = playable(ctx.block_on(client.search(&q))??);
        let st = found.first().ok_or_else(|| ToolError::new("No working station matched. Try another name or genre."))?;
        crate::net::station_info(st)
    };
    // Register the click with Radio Browser; the URL it answers is the one to open.
    if let Ok(Ok(url)) = ctx.block_on(client.register_click(&info.stationuuid)) {
        if url.starts_with("http://") || url.starts_with("https://") {
            info.stream_url = url;
        }
    }
    if info.stream_url.is_empty() {
        return Err(ToolError::new("That station has no stream address."));
    }
    proto::send_json("station", &serde_json::to_value(&info)?);
    Ok(json!({
        "station": info.name,
        "stationuuid": info.stationuuid,
        "stream_url": info.stream_url,
        "favicon": info.favicon,
        "tags": info.tags,
        "country": info.country,
        "codec": info.codec,
        "bitrate": info.bitrate,
    }))
}

fn radio_stations(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let list = if p.param_str("list").as_deref() == Some("recent") { "recent" } else { "favorites" };
    let stations = store::stations(ctx.db()?, USER, list, 50)?;
    let brief = pick(&stations, &["stationuuid", "name", "country", "tags", "favorite", "play_count"], 50);
    Ok(json!({ "list": list, "count": brief.len(), "stations": brief }))
}

fn radio_favorite(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let on = p.param_bool("on").unwrap_or(true);
    let playing = player().filter(|ps| ps.kind == "station" && !ps.stationuuid.is_empty());
    let uuid = s(p, "stationuuid").or_else(|| playing.as_ref().map(|ps| ps.stationuuid.clone())).ok_or_else(|| ToolError::new("No station is playing. Pass a stationuuid from music_radio_search."))?;
    let mut info = StationInfo { stationuuid: uuid.clone(), ..Default::default() };
    if let Some(ps) = playing.filter(|ps| ps.stationuuid == uuid) {
        info.name = ps.station;
    }
    if let Ok(Ok(Some(st))) = ctx.block_on(RadioBrowserClient::new().by_uuid(&uuid)) {
        info = crate::net::station_info(&st);
    }
    store::set_station_favorite(db, USER, &info, on)?;
    refresh();
    if PlayerState::read().is_some_and(|ps| ps.stationuuid == uuid) {
        lite_core::bus::send(proto::PLAYER, "refresh");
    }
    Ok(json!({ "stationuuid": uuid, "station": info.name, "favorite": on }))
}

/* ── the tools ───────────────────────────────────────────────── */

fn pins(_c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    lite_ui::i18n::load(APP, include_str!("../i18n/en.json"));
    let groups = [model::tag_groups(crate::Section::Home), model::tag_groups(crate::Section::Radio)].concat();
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
    let selection = json!({
        "track_ids": ids,
        "discover_ids": { "type": ["array", "string"], "items": { "type": "string" }, "description": "Ids from music_discover: tracks, or a whole concert, album or playlist." },
        "playlist": { "type": "string", "description": "Id or name." },
        "album": { "type": "string" },
        "artist": { "type": "string" },
        "genre": { "type": "string" },
        "folder": { "type": "string", "description": "e.g. ~/Music/Jazz" },
        "favorites": { "type": "boolean" },
        "view": { "type": "string", "enum": ["recent", "top", "added"] },
        "query": { "type": "string" },
        "path": { "type": "string", "description": "An audio file or folder in the home, e.g. Downloads/song.mp3; played even outside the library." },
        "paths": { "type": ["array", "string"], "items": { "type": "string" } }
    });
    let with = |extra: Value| {
        let mut props = selection.as_object().cloned().unwrap_or_default();
        if let Value::Object(m) = extra {
            props.extend(m);
        }
        props
    };
    vec![
        tool("music_browse", browse)
            .description("List the library: albums narrow by artist/genre, songs by artist/album/genre, folders lists a folder's sub-folders and tracks.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "view": { "type": "string", "enum": ["summary", "artists", "albums", "songs", "genres", "folders", "favorites", "recent", "top", "added"], "default": "summary" },
                    "artist": { "type": "string" },
                    "album": { "type": "string" },
                    "genre": { "type": "string" },
                    "folder": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 50 }
                }
            }))
            .read_only(),
        tool("music_control", control)
            .description("Control what plays (a track or a station). seek takes seconds (\"+30\"/\"-10\" relative), volume 0 to 100 (\"+10\" relative), shuffle true/false, repeat off/all/one.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "enum": COMMANDS },
                    "value": { "type": ["number", "string", "boolean"] }
                },
                "required": ["command"]
            })),
        tool("music_discover", discover_tool)
            .description("Find free, legal music to stream (not the user's library). Returns tracks and collections with ids for music_play discover_ids.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "source": { "type": "string", "enum": ["audius", "archive", "jamendo"], "description": "audius (default): independent artists; archive: Internet Archive, live concerts and old records; jamendo: only with the user's own client ID." },
                    "query": { "type": "string" },
                    "genre": { "type": "string", "enum": discover::GENRES },
                    "mood": { "type": "string", "enum": discover::MOODS, "description": "Audius and Jamendo." },
                    "view": { "type": "string", "enum": ["trending", "playlists", "featured", "live"], "description": "playlists on Audius, featured on Jamendo, live on the Archive." },
                    "collection": { "type": "string", "enum": discover::COLLECTIONS, "description": "Archive only." },
                    "id": { "type": "string", "description": "A collection id: list its tracks." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 15 }
                }
            }))
            .read_only()
            .open_world(),
        tool("music_download", download)
            .description("Save a streamed track as a file in ~/Music/<Artist>/<Album or Discover>/ and add it to the library, only when its licence allows it (downloadable Jamendo tracks, Creative Commons or public domain Archive items; never Audius).")
            .schema(json!({ "type": "object", "properties": { "id": { "type": "string", "description": "A discover track id or a streamed track's id; default the one playing." } } }))
            .open_world(),
        tool("music_favorite", favorite)
            .description("Mark tracks as favourites or unmark them; without track_ids, the track playing now.")
            .schema(json!({ "type": "object", "properties": { "track_ids": ids, "on": { "type": "boolean", "default": true } } }))
            .idempotent(),
        tool("music_library", library_tool)
            .description("The library's folders, counts and scan state; scan (incremental unless full) or change the folders (~/... in the home, or under /media, /mnt).")
            .schema(json!({
                "type": "object",
                "properties": {
                    "scan": { "type": "boolean" },
                    "full": { "type": "boolean", "description": "Read every file again." },
                    "add_folders": { "type": ["array", "string"], "items": { "type": "string" } },
                    "remove_folders": { "type": ["array", "string"], "items": { "type": "string" } },
                    "online_lookup": { "type": "boolean", "description": "Fill missing tags and covers from MusicBrainz." }
                }
            })),
        tool("music_lookup", lookup)
            .description("Look tracks up on MusicBrainz now to fill a missing title, artist, album, year or cover (shown in the library, files untouched). Nothing given: the track playing now.")
            .schema(json!({ "type": "object", "properties": { "track_ids": ids, "album": { "type": "string" }, "artist": { "type": "string" } } }))
            .open_world(),
        tool("music_now_playing", now_playing)
            .description("What plays now: kind (track, station, none), title, artist, album or station, position, volume, shuffle, repeat, queue length.")
            .read_only(),
        tool("music_pins", pins).title("Pinned tags").description(pinned::TOOL_ABOUT).schema(pinned::tool_schema()),
        tool("music_play", play)
            .description("Play music, replacing the queue: one selection (track_ids, discover_ids, playlist, album with artist, artist, genre, folder, favorites, view, query, path/paths). Nothing named plays the whole library.")
            .aliases(&["play_music", "play_song"])
            .schema(json!({
                "type": "object",
                "properties": with(json!({
                    "shuffle": { "type": "boolean" },
                    "start": { "type": "integer", "minimum": 0, "description": "Index to start at." }
                }))
            })),
        tool("music_playlist_create", playlist_create)
            .description("Create a playlist, filled with an optional music_play selection.")
            .schema(json!({ "type": "object", "properties": with(json!({ "name": { "type": "string" } })), "required": ["name"] })),
        tool("music_playlist_edit", playlist_edit)
            .description("Change a playlist: rename (name), add (a music_play selection, optional position), remove (positions from 0 or track_ids), move (from, to), delete. Ask the user before delete.")
            .schema(json!({
                "type": "object",
                "properties": with(json!({
                    "op": { "type": "string", "enum": ["rename", "add", "remove", "move", "delete"] },
                    "name": { "type": "string" },
                    "positions": { "type": "array", "items": { "type": "integer", "minimum": 0 } },
                    "from": { "type": "integer", "minimum": 0 },
                    "to": { "type": "integer", "minimum": 0 },
                    "position": { "type": "integer", "minimum": 0 }
                })),
                "required": ["playlist", "op"]
            })),
        tool("music_playlists", playlists)
            .description("The user's playlists, or one playlist's tracks.")
            .schema(json!({ "type": "object", "properties": { "playlist": { "type": "string", "description": "Id or name." } } }))
            .read_only(),
        tool("music_queue", queue)
            .description("Add a music_play selection to the queue without interrupting; position next or end (default).")
            .schema(json!({
                "type": "object",
                "properties": with(json!({ "position": { "type": "string", "enum": ["next", "end"], "default": "end" } }))
            })),
        tool("music_radio_favorite", radio_favorite)
            .description("Keep a station as a favourite or drop it; without stationuuid, the station playing now.")
            .schema(json!({ "type": "object", "properties": { "stationuuid": { "type": "string" }, "on": { "type": "boolean", "default": true } } }))
            .idempotent()
            .open_world(),
        tool("music_radio_play", radio_play)
            .description("Tune in a station: stationuuid exactly, favorite one of the user's favourites by name, else the most voted match for query (\"BBC\") or tag (\"jazz\").")
            .aliases(&["tune_radio"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "tag": { "type": "string" },
                    "stationuuid": { "type": "string" },
                    "favorite": { "type": "string" }
                }
            }))
            .open_world(),
        tool("music_radio_search", radio_search)
            .description("Search internet radio stations (Radio Browser), ranked by votes, with the stationuuid music_radio_play takes.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "tag": { "type": "string" },
                    "country": { "type": "string" },
                    "language": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 }
                }
            }))
            .read_only()
            .open_world(),
        tool("music_radio_stations", radio_stations)
            .description("The user's favourite or recently played stations.")
            .schema(json!({ "type": "object", "properties": { "list": { "type": "string", "enum": ["favorites", "recent"], "default": "favorites" } } }))
            .read_only(),
        tool("music_search", search)
            .description("Search the library (titles, artists, albums, genres, file names): tracks with ids, albums, artists.")
            .schema(json!({
                "type": "object",
                "properties": { "query": { "type": "string" }, "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 } },
                "required": ["query"]
            }))
            .read_only(),
        tool("music_stop", stop)
            .description("Stop whatever plays (a track or a station).")
            .aliases(&["stop_music"])
            .idempotent(),
        tool("music_write_tags", write_tags)
            .description("Write tags into the user's music file; only when the user asked. apply_found writes what music_lookup found; without track_id, the track playing now.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "track_id": { "type": "string" },
                    "apply_found": { "type": "boolean" },
                    "title": { "type": "string" },
                    "artist": { "type": "string" },
                    "album": { "type": "string" },
                    "album_artist": { "type": "string" },
                    "genre": { "type": "string" },
                    "year": { "type": "integer" },
                    "track_no": { "type": "integer" },
                    "disc_no": { "type": "integer" }
                }
            }))
            .destructive(),
    ]
}
