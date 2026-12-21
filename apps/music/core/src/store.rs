//! The user's own music data: playlists, favourites, play history and the
//! radio stations they kept (favourites) or played (recent).

use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_opt_text, as_text};

use crate::library::{self, TrackFilter};

const MAX_PLAYLIST: usize = 5000;
const MAX_PLAYS_KEPT: i64 = 2000;

fn clean_name(name: &str) -> Result<String, AppError> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(120).collect();
    if n.is_empty() {
        Err(AppError::BadRequest("a playlist needs a name".into()))
    } else {
        Ok(n)
    }
}

/// Only ids of tracks this user has, in the given order, each kept as given
/// (a playlist may hold a track twice).
fn own_ids(db: &Db, uid: &str, ids: &[String]) -> Result<Vec<String>, AppError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let known: std::collections::HashSet<String> = library::tracks(
        db,
        uid,
        &TrackFilter { ids: Some(ids.join(",")), limit: Some(5000), ..Default::default() },
    )?
    .into_iter()
    .map(|t| t.id)
    .collect();
    Ok(ids.iter().filter(|id| known.contains(*id)).cloned().collect())
}

/* ── Favourites ──────────────────────────────────────────────── */

pub fn set_favorite(db: &Db, uid: &str, ids: &[String], on: bool) -> Result<usize, AppError> {
    let ids = own_ids(db, uid, ids)?;
    for id in &ids {
        let args = [Value::text(uid), Value::text(id)];
        if on {
            db.execute("INSERT OR IGNORE INTO music_favorites (user_id, track_id) VALUES (?1, ?2)", &args)?;
        } else {
            db.execute("DELETE FROM music_favorites WHERE user_id = ?1 AND track_id = ?2", &args)?;
        }
    }
    Ok(ids.len())
}

/* ── Plays ───────────────────────────────────────────────────── */

pub fn record_play(db: &Db, uid: &str, id: &str) -> Result<bool, AppError> {
    let changed = db.execute(
        "UPDATE music_tracks SET play_count = play_count + 1, last_played = datetime('now') \
         WHERE user_id = ?1 AND id = ?2",
        &[Value::text(uid), Value::text(id)],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    db.execute(
        "INSERT INTO music_plays (user_id, track_id) VALUES (?1, ?2)",
        &[Value::text(uid), Value::text(id)],
    )?;
    db.execute(
        "DELETE FROM music_plays WHERE user_id = ?1 AND id <= \
         (SELECT id FROM music_plays WHERE user_id = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
        &[Value::text(uid), Value::Int(MAX_PLAYS_KEPT)],
    )?;
    Ok(true)
}

/* ── Playlists ───────────────────────────────────────────────── */

pub fn playlists(db: &Db, uid: &str) -> Result<Json, AppError> {
    let rows = db.query(
        &format!(
            "SELECT p.id, p.name, p.updated_at, COUNT(i.track_id), COALESCE(SUM(t.duration_ms), 0), \
             (SELECT {cover} FROM music_playlist_items i2 JOIN music_tracks t ON t.id = i2.track_id \
              WHERE i2.playlist_id = p.id AND {cover} <> '' ORDER BY i2.position LIMIT 1) \
             FROM music_playlists p \
             LEFT JOIN music_playlist_items i ON i.playlist_id = p.id \
             LEFT JOIN music_tracks t ON t.id = i.track_id \
             WHERE p.user_id = ?1 GROUP BY p.id ORDER BY p.name COLLATE NOCASE",
            cover = library::D_COVER
        ),
        &[Value::text(uid)],
    )?;
    Ok(Json::Array(
        rows.iter()
            .map(|r| {
                json!({
                    "id": as_text(&r[0]),
                    "name": as_text(&r[1]),
                    "updated_at": as_text(&r[2]),
                    "tracks": as_int(&r[3]),
                    "duration_ms": as_int(&r[4]),
                    "cover_url": as_opt_text(&r[5]).and_then(|k| library::cover_url(&k)),
                })
            })
            .collect(),
    ))
}

/// A playlist by id, or by name (case-insensitive) for the assistant.
pub fn find_playlist(db: &Db, uid: &str, id_or_name: &str) -> Result<Option<(String, String)>, AppError> {
    let rows = db.query(
        "SELECT id, name FROM music_playlists WHERE user_id = ?1 AND (id = ?2 OR lower(name) = lower(?2)) \
         ORDER BY id = ?2 DESC LIMIT 1",
        &[Value::text(uid), Value::text(id_or_name.trim())],
    )?;
    Ok(rows.first().map(|r| (as_text(&r[0]), as_text(&r[1]))))
}

pub fn playlist_track_ids(db: &Db, id: &str) -> Result<Vec<String>, AppError> {
    Ok(db
        .query(
            "SELECT track_id FROM music_playlist_items WHERE playlist_id = ?1 ORDER BY position",
            &[Value::text(id)],
        )?
        .iter()
        .map(|r| as_text(&r[0]))
        .collect())
}

/// The playlist's tracks in order (duplicates kept).
pub fn playlist_tracks(db: &Db, uid: &str, id: &str) -> Result<Vec<library::Track>, AppError> {
    let ids = playlist_track_ids(db, id)?;
    let tracks = library::tracks(db, uid, &TrackFilter { ids: Some(ids.join(",")), limit: Some(5000), ..Default::default() })?;
    let by_id: std::collections::HashMap<&str, &library::Track> = tracks.iter().map(|t| (t.id.as_str(), t)).collect();
    Ok(ids.iter().filter_map(|i| by_id.get(i.as_str()).map(|t| (*t).clone())).collect())
}

fn write_items(db: &Db, uid: &str, id: &str, ids: &[String]) -> Result<(), AppError> {
    db.execute("DELETE FROM music_playlist_items WHERE playlist_id = ?1", &[Value::text(id)])?;
    for (pos, track) in ids.iter().take(MAX_PLAYLIST).enumerate() {
        db.execute(
            "INSERT INTO music_playlist_items (playlist_id, position, track_id) VALUES (?1, ?2, ?3)",
            &[Value::text(id), Value::Int(pos as i64), Value::text(track)],
        )?;
    }
    db.execute(
        "UPDATE music_playlists SET updated_at = datetime('now') WHERE id = ?1",
        &[Value::text(id)],
    )?;
    crate::search::playlist_changed(db, uid, id);
    Ok(())
}

/// Renumber positions after tracks left the library.
pub fn compact_all_playlists(db: &Db, uid: &str) -> Result<(), AppError> {
    let ids: Vec<String> = db
        .query("SELECT id FROM music_playlists WHERE user_id = ?1", &[Value::text(uid)])?
        .iter()
        .map(|r| as_text(&r[0]))
        .collect();
    for id in ids {
        let items = playlist_track_ids(db, &id)?;
        write_items(db, uid, &id, &items)?;
    }
    Ok(())
}

pub fn create_playlist(db: &Db, uid: &str, name: &str, ids: &[String]) -> Result<String, AppError> {
    let name = clean_name(name)?;
    let id = uuid::Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO music_playlists (id, user_id, name) VALUES (?1, ?2, ?3)",
        &[Value::text(&id), Value::text(uid), Value::text(&name)],
    )?;
    let ids = own_ids(db, uid, ids)?;
    write_items(db, uid, &id, &ids)?;
    Ok(id)
}

fn owned(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    let rows = db.query(
        "SELECT 1 FROM music_playlists WHERE id = ?1 AND user_id = ?2",
        &[Value::text(id), Value::text(uid)],
    )?;
    if rows.is_empty() {
        Err(AppError::NotFound("playlist not found".into()))
    } else {
        Ok(())
    }
}

pub fn rename_playlist(db: &Db, uid: &str, id: &str, name: &str) -> Result<(), AppError> {
    owned(db, uid, id)?;
    let name = clean_name(name)?;
    db.execute(
        "UPDATE music_playlists SET name = ?1, updated_at = datetime('now') WHERE id = ?2",
        &[Value::text(name), Value::text(id)],
    )?;
    crate::search::playlist_changed(db, uid, id);
    Ok(())
}

pub fn delete_playlist(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    owned(db, uid, id)?;
    db.execute("DELETE FROM music_playlist_items WHERE playlist_id = ?1", &[Value::text(id)])?;
    db.execute("DELETE FROM music_playlists WHERE id = ?1", &[Value::text(id)])?;
    crate::search::playlist_gone(uid, id);
    Ok(())
}

/// Replace the whole order (the window's drag-and-drop result).
pub fn set_playlist_tracks(db: &Db, uid: &str, id: &str, ids: &[String]) -> Result<(), AppError> {
    owned(db, uid, id)?;
    let ids = own_ids(db, uid, ids)?;
    write_items(db, uid, id, &ids)
}

/// Insert tracks at `position` (end when absent or past the end).
pub fn add_to_playlist(db: &Db, uid: &str, id: &str, ids: &[String], position: Option<usize>) -> Result<usize, AppError> {
    owned(db, uid, id)?;
    let add = own_ids(db, uid, ids)?;
    let mut items = playlist_track_ids(db, id)?;
    let at = position.unwrap_or(items.len()).min(items.len());
    let n = add.len();
    items.splice(at..at, add);
    write_items(db, uid, id, &items)?;
    Ok(n)
}

/// Remove items by position (preferred: exact) or every occurrence of ids.
pub fn remove_from_playlist(
    db: &Db,
    uid: &str,
    id: &str,
    positions: &[usize],
    ids: &[String],
) -> Result<usize, AppError> {
    owned(db, uid, id)?;
    let items = playlist_track_ids(db, id)?;
    let before = items.len();
    let kept: Vec<String> = items
        .into_iter()
        .enumerate()
        .filter(|(i, t)| !positions.contains(i) && !ids.contains(t))
        .map(|(_, t)| t)
        .collect();
    let removed = before - kept.len();
    write_items(db, uid, id, &kept)?;
    Ok(removed)
}

pub fn move_in_playlist(db: &Db, uid: &str, id: &str, from: usize, to: usize) -> Result<(), AppError> {
    owned(db, uid, id)?;
    let mut items = playlist_track_ids(db, id)?;
    if from >= items.len() {
        return Err(AppError::BadRequest("no track at that position".into()));
    }
    let t = items.remove(from);
    let to = to.min(items.len());
    items.insert(to, t);
    write_items(db, uid, id, &items)
}

/* ── Radio stations ──────────────────────────────────────────── */

/// The station fields the window and the tools pass around.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct StationInfo {
    pub stationuuid: String,
    pub name: String,
    pub stream_url: String,
    pub favicon: String,
    pub tags: String,
    pub country: String,
    pub codec: String,
    pub bitrate: i64,
}

fn clip(s: &str, n: usize) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(n).collect()
}

fn upsert_station(db: &Db, uid: &str, s: &StationInfo) -> Result<(), AppError> {
    let uuid = clip(&s.stationuuid, 64);
    if uuid.is_empty() {
        return Err(AppError::BadRequest("stationuuid required".into()));
    }
    let url = clip(&s.stream_url, 2000);
    if !url.is_empty() && !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(AppError::BadRequest("stream_url must be http(s)".into()));
    }
    let favicon = clip(&s.favicon, 2000);
    let favicon = if favicon.starts_with("http://") || favicon.starts_with("https://") { favicon } else { String::new() };
    db.execute(
        "INSERT INTO music_stations (user_id, stationuuid, name, stream_url, favicon, tags, country, codec, bitrate) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
         ON CONFLICT(user_id, stationuuid) DO UPDATE SET \
           name = CASE WHEN excluded.name <> '' THEN excluded.name ELSE name END, \
           stream_url = CASE WHEN excluded.stream_url <> '' THEN excluded.stream_url ELSE stream_url END, \
           favicon = CASE WHEN excluded.favicon <> '' THEN excluded.favicon ELSE favicon END, \
           tags = CASE WHEN excluded.tags <> '' THEN excluded.tags ELSE tags END, \
           country = CASE WHEN excluded.country <> '' THEN excluded.country ELSE country END, \
           codec = CASE WHEN excluded.codec <> '' THEN excluded.codec ELSE codec END, \
           bitrate = CASE WHEN excluded.bitrate > 0 THEN excluded.bitrate ELSE bitrate END",
        &[
            Value::text(uid),
            Value::text(uuid),
            Value::text(clip(&s.name, 200)),
            Value::text(url),
            Value::text(favicon),
            Value::text(clip(&s.tags, 300)),
            Value::text(clip(&s.country, 80)),
            Value::text(clip(&s.codec, 20)),
            Value::Int(s.bitrate.clamp(0, 10_000)),
        ],
    )?;
    Ok(())
}

pub fn station_played(db: &Db, uid: &str, s: &StationInfo) -> Result<(), AppError> {
    upsert_station(db, uid, s)?;
    db.execute(
        "UPDATE music_stations SET play_count = play_count + 1, last_played = datetime('now') \
         WHERE user_id = ?1 AND stationuuid = ?2",
        &[Value::text(uid), Value::text(clip(&s.stationuuid, 64))],
    )?;
    crate::search::station_changed(db, uid, &clip(&s.stationuuid, 64), false);
    Ok(())
}

pub fn set_station_favorite(db: &Db, uid: &str, s: &StationInfo, on: bool) -> Result<(), AppError> {
    upsert_station(db, uid, s)?;
    db.execute(
        "UPDATE music_stations SET favorite = ?3 WHERE user_id = ?1 AND stationuuid = ?2",
        &[Value::text(uid), Value::text(clip(&s.stationuuid, 64)), Value::Int(on as i64)],
    )?;
    crate::search::station_changed(db, uid, &clip(&s.stationuuid, 64), true);
    Ok(())
}

/// `favorites` or `recent` stations, as Radio Browser-shaped rows the
/// station grid already knows (`url_resolved`), plus `favorite`.
pub fn stations(db: &Db, uid: &str, list: &str, limit: i64) -> Result<Json, AppError> {
    let (filter, order) = match list {
        "favorites" => ("favorite = 1", "name COLLATE NOCASE"),
        _ => ("last_played IS NOT NULL", "last_played DESC"),
    };
    let rows = db.query(
        &format!(
            "SELECT stationuuid, name, stream_url, favicon, tags, country, codec, bitrate, favorite, \
             play_count, last_played FROM music_stations WHERE user_id = ?1 AND {filter} \
             ORDER BY {order} LIMIT ?2"
        ),
        &[Value::text(uid), Value::Int(limit.clamp(1, 500))],
    )?;
    Ok(Json::Array(
        rows.iter()
            .map(|r| {
                json!({
                    "stationuuid": as_text(&r[0]),
                    "name": as_text(&r[1]),
                    "url_resolved": as_text(&r[2]),
                    "favicon": as_text(&r[3]),
                    "tags": as_text(&r[4]),
                    "country": as_text(&r[5]),
                    "codec": as_text(&r[6]),
                    "bitrate": as_int(&r[7]),
                    "favorite": as_int(&r[8]) != 0,
                    "play_count": as_int(&r[9]),
                    "last_played": as_opt_text(&r[10]),
                })
            })
            .collect(),
    ))
}

pub fn favorite_station_ids(db: &Db, uid: &str) -> Result<Vec<String>, AppError> {
    Ok(db
        .query("SELECT stationuuid FROM music_stations WHERE user_id = ?1 AND favorite = 1", &[Value::text(uid)])?
        .iter()
        .map(|r| as_text(&r[0]))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::test_db;

    fn add_track(db: &Db, uid: &str, id: &str, title: &str) {
        db.execute(
            "INSERT INTO music_tracks (id, user_id, path, folder, title) VALUES (?1, ?2, ?3, '/m', ?4)",
            &[Value::text(id), Value::text(uid), Value::text(format!("/m/{id}.mp3")), Value::text(title)],
        )
        .unwrap();
    }

    fn titles(db: &Db, uid: &str, pl: &str) -> Vec<String> {
        playlist_tracks(db, uid, pl).unwrap().into_iter().map(|t| t.title).collect()
    }

    #[test]
    fn playlists_create_reorder_and_belong_to_their_owner() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db::open(dir.path());
        for (id, t) in [("a", "A"), ("b", "B"), ("c", "C")] {
            add_track(&db, "u", id, t);
        }
        add_track(&db, "other", "z", "Z");
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let pl = create_playlist(&db, "u", "  Road trip ", &s(&["a", "b", "z"])).unwrap();
        assert_eq!(titles(&db, "u", &pl), vec!["A", "B"], "another user's track is dropped");
        add_to_playlist(&db, "u", &pl, &s(&["c"]), Some(0)).unwrap();
        assert_eq!(titles(&db, "u", &pl), vec!["C", "A", "B"]);
        move_in_playlist(&db, "u", &pl, 0, 2).unwrap();
        assert_eq!(titles(&db, "u", &pl), vec!["A", "B", "C"]);
        remove_from_playlist(&db, "u", &pl, &[1], &[]).unwrap();
        assert_eq!(titles(&db, "u", &pl), vec!["A", "C"]);
        set_playlist_tracks(&db, "u", &pl, &s(&["c", "a", "a"])).unwrap();
        assert_eq!(titles(&db, "u", &pl), vec!["C", "A", "A"]);
        rename_playlist(&db, "u", &pl, "Drive").unwrap();
        assert_eq!(find_playlist(&db, "u", "drive").unwrap().unwrap().0, pl);
        assert!(rename_playlist(&db, "other", &pl, "Mine").is_err());
        assert!(create_playlist(&db, "u", "   ", &[]).is_err());
        let list = playlists(&db, "u").unwrap();
        assert_eq!(list[0]["tracks"], 3);
        library::remove_tracks(&db, "u", &s(&["a"])).unwrap();
        assert_eq!(titles(&db, "u", &pl), vec!["C"]);
        delete_playlist(&db, "u", &pl).unwrap();
        assert!(playlists(&db, "u").unwrap().as_array().unwrap().is_empty());
    }

    #[test]
    fn favourites_plays_and_stations() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db::open(dir.path());
        add_track(&db, "u", "a", "A");
        add_track(&db, "u", "b", "B");
        set_favorite(&db, "u", &["a".into()], true).unwrap();
        let favs = library::tracks(&db, "u", &TrackFilter { favorites: Some(true), ..Default::default() }).unwrap();
        assert_eq!(favs.len(), 1);
        assert!(favs[0].favorite);
        assert!(record_play(&db, "u", "b").unwrap());
        assert!(record_play(&db, "u", "a").unwrap());
        assert!(!record_play(&db, "u", "nope").unwrap());
        let recent: Vec<String> = library::recent(&db, "u", 10).unwrap().into_iter().map(|t| t.title).collect();
        assert_eq!(recent, vec!["A", "B"]);

        let st = StationInfo {
            stationuuid: "s1".into(),
            name: "Jazz FM".into(),
            stream_url: "https://stream.example/jazz".into(),
            ..Default::default()
        };
        station_played(&db, "u", &st).unwrap();
        assert_eq!(stations(&db, "u", "recent", 10).unwrap()[0]["name"], "Jazz FM");
        assert!(stations(&db, "u", "favorites", 10).unwrap().as_array().unwrap().is_empty());
        set_station_favorite(&db, "u", &StationInfo { stationuuid: "s1".into(), ..Default::default() }, true).unwrap();
        let favs = stations(&db, "u", "favorites", 10).unwrap();
        assert_eq!(favs[0]["url_resolved"], "https://stream.example/jazz", "a bare favourite keeps the known url");
        assert!(station_played(&db, "u", &StationInfo { stationuuid: "s2".into(), stream_url: "file:///etc".into(), ..Default::default() }).is_err());
    }
}
