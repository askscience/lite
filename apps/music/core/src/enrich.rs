//! Filling the gaps of the library from MusicBrainz and the Cover Art
//! Archive: a track with no album or artist tag, a file named "Artist -
//! Title.mp3" with no tags at all, an album with no cover anywhere.
//!
//! The result is stored beside the file's tags (`mb_*` columns) and the cover
//! in the cover cache; the files themselves are never changed here (see
//! `tags::write_tags`, which only runs when the user asks). Each question is
//! asked once per user: answers, including "nothing found", are kept in
//! `music_lookups`. MusicBrainz's one-request-per-second rule is enforced in
//! `artwork.rs`, and a background pass stops after a fixed number of
//! questions so a big untagged library is filled a little at a time.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde_json::json;

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_text;

use crate::artwork::{self, Found};
use crate::{covers, paths, tags};

/// Questions one background pass may ask.
pub const BACKGROUND_LOOKUPS: usize = 40;

#[derive(Debug, Clone)]
pub struct Row {
    pub id: String,
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub has_cover: bool,
}

/// One question to MusicBrainz: an album (all its tracks) or a single track.
#[derive(Debug, Clone, PartialEq)]
pub struct Unit {
    pub key: String,
    pub artist: Option<String>,
    /// Album units: the album; track units: empty.
    pub album: String,
    /// Track units: the title (from the tag or the file name).
    pub title: String,
    pub ids: Vec<String>,
    pub needs_cover: bool,
}

/// Group tracks into questions: tracks with an album tag share their album's
/// question; tracks without one are asked about one by one.
pub fn units(rows: &[Row]) -> Vec<Unit> {
    let mut out: Vec<Unit> = Vec::new();
    let mut by_album: HashMap<String, usize> = HashMap::new();
    for r in rows {
        let (guess_artist, guess_title) = tags::guess_from_filename(Path::new(&r.path));
        let artist = [&r.album_artist, &r.artist]
            .iter()
            .map(|s| s.trim().to_string())
            .find(|s| !s.is_empty())
            .or(guess_artist);
        if !r.album.trim().is_empty() {
            let key = format!(
                "release:{}|{}",
                artist.clone().unwrap_or_default().to_lowercase(),
                r.album.trim().to_lowercase()
            );
            match by_album.get(&key) {
                Some(&i) => {
                    out[i].ids.push(r.id.clone());
                    out[i].needs_cover |= !r.has_cover;
                    if out[i].title.is_empty() {
                        out[i].title = r.title.clone();
                    }
                }
                None => {
                    by_album.insert(key.clone(), out.len());
                    out.push(Unit {
                        key,
                        artist,
                        album: r.album.trim().to_string(),
                        title: r.title.clone(),
                        ids: vec![r.id.clone()],
                        needs_cover: !r.has_cover,
                    });
                }
            }
        } else {
            let title = if r.title.trim().is_empty() { guess_title } else { r.title.trim().to_string() };
            if title.is_empty() {
                continue;
            }
            out.push(Unit {
                key: format!(
                    "recording:{}|{}",
                    artist.clone().unwrap_or_default().to_lowercase(),
                    title.to_lowercase()
                ),
                artist,
                album: String::new(),
                title,
                ids: vec![r.id.clone()],
                needs_cover: !r.has_cover,
            });
        }
    }
    out
}

fn running() -> &'static Mutex<HashSet<String>> {
    static R: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashSet::new()))
}

pub fn is_running(uid: &str) -> bool {
    running().lock().map(|r| r.contains(uid)).unwrap_or(false)
}

struct Claim(String);
impl Drop for Claim {
    fn drop(&mut self) {
        if let Ok(mut r) = running().lock() {
            r.remove(&self.0);
        }
    }
}

fn claim(uid: &str) -> Option<Claim> {
    let mut r = running().lock().ok()?;
    if r.insert(uid.to_string()) {
        Some(Claim(uid.to_string()))
    } else {
        None
    }
}

const ROW_COLS: &str = "id, path, title, artist, album, album_artist, (cover <> '' OR mb_cover <> '')";

fn rows_from(db: &Db, sql: &str, args: &[Value]) -> Result<Vec<Row>, AppError> {
    Ok(db
        .query(sql, args)?
        .iter()
        .map(|r| Row {
            id: as_text(&r[0]),
            path: as_text(&r[1]),
            title: as_text(&r[2]),
            artist: as_text(&r[3]),
            album: as_text(&r[4]),
            album_artist: as_text(&r[5]),
            has_cover: lite_compat::util::as_int(&r[6]) != 0,
        })
        .collect())
}

fn cached(db: &Db, uid: &str, key: &str) -> Option<(bool, Found, String)> {
    let rows = db
        .query(
            "SELECT found, data FROM music_lookups WHERE user_id = ?1 AND key = ?2",
            &[Value::text(uid), Value::text(key)],
        )
        .ok()?;
    let r = rows.first()?;
    let data: serde_json::Value = serde_json::from_str(&as_text(&r[1])).unwrap_or_default();
    let found: Found = serde_json::from_value(data.get("found").cloned().unwrap_or_default()).unwrap_or_default();
    let cover = data.get("cover").and_then(|c| c.as_str()).unwrap_or("").to_string();
    Some((lite_compat::util::as_int(&r[0]) != 0, found, cover))
}

fn remember(db: &Db, uid: &str, key: &str, found: Option<&Found>, cover: &str) -> Result<(), AppError> {
    let data = json!({ "found": found, "cover": cover }).to_string();
    db.execute(
        "INSERT INTO music_lookups (user_id, key, found, data) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(user_id, key) DO UPDATE SET found = excluded.found, data = excluded.data, \
         looked_up_at = datetime('now')",
        &[Value::text(uid), Value::text(key), Value::Int(found.is_some() as i64), Value::text(data)],
    )?;
    Ok(())
}

fn apply(db: &Db, uid: &str, unit: &Unit, found: Option<&Found>, cover: &str) -> Result<usize, AppError> {
    let mut filled = 0;
    for id in &unit.ids {
        let args_base = [Value::text(uid), Value::text(id)];
        if let Some(f) = found {
            // A track question found the track itself; an album question
            // knows the album, not each title.
            let title = if unit.album.is_empty() { f.title.clone() } else { String::new() };
            filled += db.execute(
                "UPDATE music_tracks SET mb_title = ?3, mb_artist = ?4, mb_album = ?5, mb_year = ?6, \
                 mb_release = ?7 WHERE user_id = ?1 AND id = ?2",
                &[
                    args_base[0].clone(),
                    args_base[1].clone(),
                    Value::text(title),
                    Value::text(&f.artist),
                    Value::text(&f.album),
                    Value::Int(f.year),
                    Value::text(&f.release),
                ],
            )?;
        }
        if !cover.is_empty() {
            db.execute(
                "UPDATE music_tracks SET mb_cover = ?3 WHERE user_id = ?1 AND id = ?2 AND cover = ''",
                &[args_base[0].clone(), args_base[1].clone(), Value::text(cover)],
            )?;
        }
        db.execute("UPDATE music_tracks SET looked_up = 1 WHERE user_id = ?1 AND id = ?2", &args_base)?;
    }
    Ok(filled)
}

async fn ask(unit: &Unit) -> Option<Found> {
    if !unit.album.is_empty() {
        if let Some(f) = artwork::lookup_release(unit.artist.as_deref(), &unit.album).await {
            return Some(f);
        }
        if !unit.title.trim().is_empty() {
            return artwork::lookup_recording(unit.artist.as_deref(), &unit.title).await;
        }
        return None;
    }
    artwork::lookup_recording(unit.artist.as_deref(), &unit.title).await
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct Report {
    pub asked: usize,
    pub found: usize,
    pub covers: usize,
    pub tracks: usize,
    pub busy: bool,
}

async fn run_units(db: &Db, uid: &str, home: &Path, units: Vec<Unit>, max: usize, force: bool) -> Result<Report, AppError> {
    let mut rep = Report::default();
    let covers_dir = paths::covers_dir(home);
    for unit in units {
        let hit = if force { None } else { cached(db, uid, &unit.key) };
        let (found, mut cover) = match hit {
            Some((ok, f, c)) => (ok.then_some(f), c),
            None => {
                if rep.asked >= max {
                    break;
                }
                rep.asked += 1;
                (ask(&unit).await, String::new())
            }
        };
        if unit.needs_cover && cover.is_empty() {
            if let Some(release) = found.as_ref().map(|f| f.release.clone()).filter(|r| !r.is_empty()) {
                if let Some(bytes) = artwork::release_cover(&release).await {
                    if let Some(ext) = tags::sniff_image(&bytes) {
                        cover = covers::store(&covers_dir, &bytes, ext).unwrap_or_default();
                        if !cover.is_empty() {
                            rep.covers += 1;
                        }
                    }
                }
            }
        }
        remember(db, uid, &unit.key, found.as_ref(), &cover)?;
        if found.is_some() {
            rep.found += 1;
        }
        rep.tracks += apply(db, uid, &unit, found.as_ref(), &cover)?;
    }
    Ok(rep)
}

/// The background pass after a scan: tracks not asked about yet that miss
/// a title, an artist, an album or a cover.
pub async fn fill_missing(db: &Db, uid: &str, home: &Path, max: usize) -> Result<Report, AppError> {
    let Some(_claim) = claim(uid) else {
        return Ok(Report { busy: true, ..Default::default() });
    };
    let rows = rows_from(
        db,
        &format!(
            "SELECT {ROW_COLS} FROM music_tracks WHERE user_id = ?1 AND looked_up = 0 AND \
             (title = '' OR artist = '' OR album = '' OR (cover = '' AND mb_cover = '')) LIMIT 5000"
        ),
        &[Value::text(uid)],
    )?;
    run_units(db, uid, home, units(&rows), max, false).await
}

/// Ask again, now, about these tracks (the user's "look this up").
pub async fn lookup_tracks(db: &Db, uid: &str, home: &Path, ids: &[String]) -> Result<Report, AppError> {
    let Some(_claim) = claim(uid) else {
        return Ok(Report { busy: true, ..Default::default() });
    };
    let mut rows = Vec::new();
    for id in ids.iter().take(500) {
        rows.extend(rows_from(
            db,
            &format!("SELECT {ROW_COLS} FROM music_tracks WHERE user_id = ?1 AND id = ?2 AND source = ''"),
            &[Value::text(uid), Value::text(id)],
        )?);
    }
    if rows.is_empty() {
        return Err(AppError::NotFound("no such track".into()));
    }
    // A forced lookup also replaces a cover the lookup found before.
    for r in rows.iter_mut() {
        r.has_cover = r.has_cover && {
            let own = db
                .query(
                    "SELECT cover FROM music_tracks WHERE user_id = ?1 AND id = ?2",
                    &[Value::text(uid), Value::text(&r.id)],
                )
                .ok()
                .and_then(|q| q.first().map(|x| as_text(&x[0])))
                .unwrap_or_default();
            !own.is_empty()
        };
    }
    run_units(db, uid, home, units(&rows), 20, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, path: &str, title: &str, artist: &str, album: &str, cover: bool) -> Row {
        Row {
            id: id.into(),
            path: path.into(),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            album_artist: String::new(),
            has_cover: cover,
        }
    }

    #[test]
    fn tracks_group_into_album_and_track_questions() {
        let rows = vec![
            row("1", "/m/a/01.mp3", "So What", "Miles Davis", "Kind of Blue", true),
            row("2", "/m/a/02.mp3", "Blue in Green", "Miles Davis", "Kind of Blue", false),
            row("3", "/m/Nina Simone - Sinnerman.mp3", "", "", "", false),
            row("4", "/m/x.mp3", "Untitled Song", "", "", true),
        ];
        let u = units(&rows);
        assert_eq!(u.len(), 3);
        assert_eq!(u[0].key, "release:miles davis|kind of blue");
        assert_eq!(u[0].ids, vec!["1", "2"]);
        assert!(u[0].needs_cover);
        assert_eq!(u[1].key, "recording:nina simone|sinnerman");
        assert_eq!(u[1].artist.as_deref(), Some("Nina Simone"));
        assert_eq!(u[2].title, "Untitled Song");
        assert_eq!(u[2].artist, None);
        assert!(!u[2].needs_cover);
    }

    #[test]
    fn answers_fill_the_overlay_not_the_tags() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::library::test_db::open(dir.path());
        db.execute(
            "INSERT INTO music_tracks (id, user_id, path, folder, title) VALUES ('t', 'u', '/m/Nina Simone - Sinnerman.mp3', '/m', '')",
            &[],
        )
        .unwrap();
        let unit = units(&rows_from(&db, &format!("SELECT {ROW_COLS} FROM music_tracks"), &[]).unwrap()).remove(0);
        let found = Found {
            title: "Sinnerman".into(),
            artist: "Nina Simone".into(),
            album: "Pastel Blues".into(),
            year: 1965,
            release: "r".into(),
        };
        remember(&db, "u", &unit.key, Some(&found), "").unwrap();
        apply(&db, "u", &unit, Some(&found), "").unwrap();
        let t = crate::library::track(&db, "u", "t").unwrap().unwrap();
        assert_eq!((t.title.as_str(), t.album.as_str(), t.year), ("Sinnerman", "Pastel Blues", 1965));
        assert_eq!(t.found.as_ref().unwrap()["album"], "Pastel Blues", "offered for saving to the file");
        let (ok, f, _) = cached(&db, "u", &unit.key).unwrap();
        assert!(ok);
        assert_eq!(f, found);
        // Answered once: the background pass does not ask again.
        let pending = rows_from(&db, &format!("SELECT {ROW_COLS} FROM music_tracks WHERE looked_up = 0"), &[]).unwrap();
        assert!(pending.is_empty());
    }
}
