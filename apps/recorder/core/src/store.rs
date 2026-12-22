//! The recorder store: every read and write of `recorder_recordings` and
//! `recorder_settings`, shared by the REST routes and the agent tools so the
//! window and the assistant always see the same behaviour. All access goes
//! through the SDK's synchronous [`Db`] on the plugin's runtime thread.

use chrono::{DateTime, Local, NaiveDate};
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};

use crate::files::{self, DEFAULT_EXPORT_FOLDER, DEFAULT_FOLDER};
use crate::transcript::{self, Word};

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";
const COLS: &str = "id, title, path, mime, size, duration, state, chunks, tags, transcript, words, \
                    transcript_lang, transcript_state, transcript_error, peaks, created_at, updated_at";

#[derive(Debug, Clone, PartialEq)]
pub struct Recording {
    pub id: String,
    pub title: String,
    pub path: String,
    pub mime: String,
    pub size: i64,
    pub duration: f64,
    pub state: String,
    pub chunks: i64,
    pub tags: Vec<String>,
    pub transcript: String,
    pub words: String,
    pub transcript_lang: String,
    pub transcript_state: String,
    pub transcript_error: String,
    pub peaks: String,
    pub created_at: String,
    pub updated_at: String,
}

fn as_f64(v: &Value) -> f64 {
    match v {
        Value::Int(i) => *i as f64,
        Value::Text(s) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

impl Recording {
    fn from_row(r: &[Value]) -> Self {
        Recording {
            id: as_text(&r[0]),
            title: as_text(&r[1]),
            path: as_text(&r[2]),
            mime: as_text(&r[3]),
            size: as_int(&r[4]),
            duration: as_f64(&r[5]),
            state: as_text(&r[6]),
            chunks: as_int(&r[7]),
            tags: transcript::load_tags(&as_text(&r[8])),
            transcript: as_text(&r[9]),
            words: as_text(&r[10]),
            transcript_lang: as_text(&r[11]),
            transcript_state: as_text(&r[12]),
            transcript_error: as_text(&r[13]),
            peaks: as_text(&r[14]),
            created_at: as_text(&r[15]),
            updated_at: as_text(&r[16]),
        }
    }

    pub fn word_list(&self) -> Vec<Word> {
        transcript::parse_words(&self.words)
    }

    pub fn file_name(&self) -> String {
        std::path::Path::new(&self.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The local calendar day it was recorded on.
    pub fn local_day(&self) -> Option<NaiveDate> {
        DateTime::parse_from_rfc3339(&self.created_at).ok().map(|d| d.with_timezone(&Local).date_naive())
    }

    /// The list form: no words or peaks.
    pub fn summary_json(&self) -> Json {
        json!({
            "id": self.id,
            "title": self.title,
            "file": self.file_name(),
            "mime": self.mime,
            "size": self.size,
            "duration": self.duration,
            "state": self.state,
            "tags": self.tags,
            "has_transcript": !self.transcript.is_empty(),
            "transcript_state": self.transcript_state,
            "excerpt": self.transcript.chars().take(140).collect::<String>(),
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }

    /// The full form, with the transcript segments, words and peaks.
    pub fn full_json(&self, home: &std::path::Path) -> Json {
        let words = self.word_list();
        let mut v = self.summary_json();
        v["path"] = json!(files::rel_to_home(home, std::path::Path::new(&self.path)).unwrap_or_else(|| self.path.clone()));
        v["transcript"] = json!(self.transcript);
        v["segments"] = transcript::segments_json(&words);
        v["words"] = serde_json::from_str(&self.words).unwrap_or(json!([]));
        v["transcript_lang"] = json!(self.transcript_lang);
        v["transcript_error"] = json!(self.transcript_error);
        v["peaks"] = serde_json::from_str(&self.peaks).unwrap_or(Json::Null);
        v
    }
}

/* ── Settings ───────────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub folder: String,
    pub export_folder: String,
    pub auto_transcribe: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { folder: DEFAULT_FOLDER.into(), export_folder: DEFAULT_EXPORT_FOLDER.into(), auto_transcribe: true }
    }
}

pub fn settings(db: &Db, uid: &str) -> Result<Settings, AppError> {
    let rows = db.query(
        "SELECT folder, export_folder, auto_transcribe FROM recorder_settings WHERE user_id = ?1",
        &[Value::text(uid)],
    )?;
    Ok(rows
        .first()
        .map(|r| Settings { folder: as_text(&r[0]), export_folder: as_text(&r[1]), auto_transcribe: as_int(&r[2]) != 0 })
        .unwrap_or_default())
}

pub fn save_settings(db: &Db, uid: &str, s: &Settings) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO recorder_settings (user_id, folder, export_folder, auto_transcribe) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(user_id) DO UPDATE SET folder = excluded.folder, export_folder = excluded.export_folder, \
         auto_transcribe = excluded.auto_transcribe",
        &[Value::text(uid), Value::text(&s.folder), Value::text(&s.export_folder), Value::Int(s.auto_transcribe as i64)],
    )?;
    Ok(())
}

/* ── Reads ──────────────────────────────────────────────────── */

pub fn get(db: &Db, uid: &str, id: &str) -> Result<Option<Recording>, AppError> {
    let rows = db.query(
        &format!("SELECT {COLS} FROM recorder_recordings WHERE user_id = ?1 AND id = ?2"),
        &[Value::text(uid), Value::text(id)],
    )?;
    Ok(rows.first().map(|r| Recording::from_row(r)))
}

pub fn must_get(db: &Db, uid: &str, id: &str) -> Result<Recording, AppError> {
    get(db, uid, id)?.ok_or_else(|| AppError::NotFound("recording not found".into()))
}

/// Every recording of the user, newest first.
pub fn all(db: &Db, uid: &str) -> Result<Vec<Recording>, AppError> {
    let rows = db.query(
        &format!("SELECT {COLS} FROM recorder_recordings WHERE user_id = ?1 ORDER BY created_at DESC"),
        &[Value::text(uid)],
    )?;
    Ok(rows.iter().map(|r| Recording::from_row(r)).collect())
}

#[derive(Debug, Default, Clone)]
pub struct ListQuery {
    pub q: Option<String>,
    pub tag: Option<String>,
    pub day: Option<NaiveDate>,
    pub limit: Option<usize>,
}

/// A list row with where the query matched in the transcript, if it did.
#[derive(Debug, Clone)]
pub struct Hit {
    pub rec: Recording,
    pub match_text: Option<String>,
    pub match_at: Option<f64>,
}

/// Search: every word of the query must appear in the title, the tags or
/// the transcript (case and common accents ignored).
pub fn list(db: &Db, uid: &str, q: &ListQuery) -> Result<Vec<Hit>, AppError> {
    let terms: Vec<String> = q.q.as_deref().unwrap_or("").split_whitespace().map(transcript::fold).collect();
    let tag = q.tag.as_deref().map(|t| t.trim().trim_start_matches('#').to_lowercase()).filter(|t| !t.is_empty());
    let mut out = Vec::new();
    for rec in all(db, uid)? {
        if let Some(day) = q.day {
            if rec.local_day() != Some(day) {
                continue;
            }
        }
        if let Some(t) = &tag {
            if !rec.tags.contains(t) {
                continue;
            }
        }
        let mut hit = Hit { rec, match_text: None, match_at: None };
        if !terms.is_empty() {
            let hay = transcript::fold(&format!("{} {} {}", hit.rec.title, hit.rec.tags.join(" "), hit.rec.transcript));
            if !terms.iter().all(|t| hay.contains(t.as_str())) {
                continue;
            }
            let words = hit.rec.word_list();
            if let Some(seg) = terms.iter().find_map(|t| transcript::find_segment(&words, t)) {
                hit.match_text = Some(seg.text);
                hit.match_at = Some(seg.start);
            }
        }
        out.push(hit);
        if q.limit.is_some_and(|n| out.len() >= n) {
            break;
        }
    }
    Ok(out)
}

/// A recording named by id, by "latest"/"last", or by (part of) its title.
pub fn resolve(db: &Db, uid: &str, key: &str) -> Result<Recording, AppError> {
    let key = key.trim();
    if let Some(r) = get(db, uid, key)? {
        return Ok(r);
    }
    let all = all(db, uid)?;
    let lower = key.to_lowercase();
    if matches!(lower.as_str(), "latest" | "last" | "newest" | "recent" | "ultima" | "ultimo") {
        return all.into_iter().next().ok_or_else(|| AppError::NotFound("there are no recordings yet".into()));
    }
    let f = transcript::fold(key);
    if let Some(r) = all.iter().find(|r| transcript::fold(&r.title) == f) {
        return Ok(r.clone());
    }
    let mut partial = all.into_iter().filter(|r| transcript::fold(&r.title).contains(&f));
    match (partial.next(), partial.next()) {
        (Some(r), None) => Ok(r),
        (Some(_), Some(_)) => Err(AppError::BadRequest(format!("more than one recording matches \"{key}\": use its id from recorder_list"))),
        _ => Err(AppError::NotFound(format!("no recording \"{key}\" (use an id from recorder_list, or \"latest\")"))),
    }
}

/* ── Writes ─────────────────────────────────────────────────── */

pub fn create(db: &Db, uid: &str, id: &str, title: &str, path: &str, mime: &str, state: &str) -> Result<Recording, AppError> {
    db.execute(
        "INSERT INTO recorder_recordings (id, user_id, title, path, mime, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        &[Value::text(id), Value::text(uid), Value::text(title), Value::text(path), Value::text(mime), Value::text(state)],
    )?;
    crate::search::changed(db, uid, id);
    must_get(db, uid, id)
}

/// One more chunk appended: count, size and the duration so far.
pub fn record_chunk(db: &Db, uid: &str, id: &str, chunks: i64, size: i64, duration: f64) -> Result<(), AppError> {
    db.execute(
        &format!("UPDATE recorder_recordings SET chunks = ?3, size = ?4, duration = MAX(duration, CAST(?5 AS REAL)), updated_at = {NOW} WHERE user_id = ?1 AND id = ?2"),
        &[Value::text(uid), Value::text(id), Value::Int(chunks), Value::Int(size), Value::Text(duration.to_string())],
    )?;
    Ok(())
}

pub fn finish(db: &Db, uid: &str, id: &str, size: i64, duration: f64, peaks: Option<&str>) -> Result<(), AppError> {
    db.execute(
        &format!("UPDATE recorder_recordings SET state = 'ready', size = ?3, duration = ?4, peaks = COALESCE(?5, peaks), updated_at = {NOW} WHERE user_id = ?1 AND id = ?2"),
        &[
            Value::text(uid),
            Value::text(id),
            Value::Int(size),
            Value::Text(duration.to_string()),
            peaks.map(Value::text).unwrap_or(Value::Null),
        ],
    )?;
    crate::search::changed(db, uid, id);
    Ok(())
}

pub fn set_title_path(db: &Db, uid: &str, id: &str, title: &str, path: &str) -> Result<(), AppError> {
    db.execute(
        &format!("UPDATE recorder_recordings SET title = ?3, path = ?4, updated_at = {NOW} WHERE user_id = ?1 AND id = ?2"),
        &[Value::text(uid), Value::text(id), Value::text(title), Value::text(path)],
    )?;
    crate::search::changed(db, uid, id);
    Ok(())
}

pub fn set_tags(db: &Db, uid: &str, id: &str, tags: &[String]) -> Result<(), AppError> {
    db.execute(
        &format!("UPDATE recorder_recordings SET tags = ?3, updated_at = {NOW} WHERE user_id = ?1 AND id = ?2"),
        &[Value::text(uid), Value::text(id), Value::text(transcript::store_tags(tags))],
    )?;
    crate::search::changed(db, uid, id);
    Ok(())
}

pub fn set_peaks(db: &Db, uid: &str, id: &str, peaks: &str) -> Result<(), AppError> {
    db.execute(
        "UPDATE recorder_recordings SET peaks = ?3 WHERE user_id = ?1 AND id = ?2",
        &[Value::text(uid), Value::text(id), Value::text(peaks)],
    )?;
    Ok(())
}

/// The audio was replaced (trim): new file, length, peaks and words.
#[allow(clippy::too_many_arguments)]
pub fn replace_audio(db: &Db, uid: &str, id: &str, path: &str, mime: &str, size: i64, duration: f64, peaks: &str, words: &[Word]) -> Result<(), AppError> {
    let plain = transcript::plain_text(words);
    db.execute(
        &format!(
            "UPDATE recorder_recordings SET path = ?3, mime = ?4, size = ?5, duration = ?6, peaks = ?7, words = ?8, transcript = ?9, \
             updated_at = {NOW} WHERE user_id = ?1 AND id = ?2"
        ),
        &[
            Value::text(uid),
            Value::text(id),
            Value::text(path),
            Value::text(mime),
            Value::Int(size),
            Value::Text(duration.to_string()),
            Value::text(peaks),
            Value::text(if words.is_empty() { String::new() } else { transcript::words_to_string(words) }),
            Value::text(plain),
        ],
    )?;
    crate::search::changed(db, uid, id);
    Ok(())
}

pub fn set_transcript_state(db: &Db, uid: &str, id: &str, state: &str, error: &str) -> Result<(), AppError> {
    db.execute(
        &format!("UPDATE recorder_recordings SET transcript_state = ?3, transcript_error = ?4, updated_at = {NOW} WHERE user_id = ?1 AND id = ?2"),
        &[Value::text(uid), Value::text(id), Value::text(state), Value::text(error)],
    )?;
    Ok(())
}

pub fn set_transcript(db: &Db, uid: &str, id: &str, words: &[Word], lang: &str) -> Result<(), AppError> {
    db.execute(
        &format!(
            "UPDATE recorder_recordings SET words = ?3, transcript = ?4, transcript_lang = ?5, transcript_state = 'done', \
             transcript_error = '', updated_at = {NOW} WHERE user_id = ?1 AND id = ?2"
        ),
        &[
            Value::text(uid),
            Value::text(id),
            Value::text(transcript::words_to_string(words)),
            Value::text(transcript::plain_text(words)),
            Value::text(lang),
        ],
    )?;
    crate::search::changed(db, uid, id);
    Ok(())
}

pub fn delete(db: &Db, uid: &str, id: &str) -> Result<bool, AppError> {
    let n = db.execute("DELETE FROM recorder_recordings WHERE user_id = ?1 AND id = ?2", &[Value::text(uid), Value::text(id)])?;
    crate::search::gone(uid, id);
    Ok(n > 0)
}

/* ── Housekeeping ───────────────────────────────────────────── */

/// Recordings still marked as recording whose last chunk is older than
/// `minutes`: the window or the server went away mid-recording.
pub fn stale_recordings(db: &Db, minutes: i64) -> Result<Vec<(String, Recording)>, AppError> {
    let rows = db.query(
        &format!(
            "SELECT user_id, {COLS} FROM recorder_recordings WHERE state = 'recording' \
             AND updated_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?1)"
        ),
        &[Value::text(format!("-{minutes} minutes"))],
    )?;
    Ok(rows.iter().map(|r| (as_text(&r[0]), Recording::from_row(&r[1..]))).collect())
}

/// Transcriptions marked running when the process starts were cut off.
pub fn fail_interrupted_transcripts(db: &Db) -> Result<usize, AppError> {
    db.execute(
        "UPDATE recorder_recordings SET transcript_state = 'failed', transcript_error = 'interrupted' WHERE transcript_state = 'running'",
        &[],
    )
}
