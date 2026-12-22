//! Transcription jobs. A job decodes the recording to 16 kHz PCM (in Rust,
//! with ffmpeg only for what lite-audio cannot decode, Opus), sends it to
//! the Whisper sidecar block by block and stores the word-timed result.
//! [`run`] blocks: the window runs it on a worker thread with its own
//! database connection, and keeps the progress here for its rows.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use lite_compat::errors::AppError;

use lite_compat::db::Db;

use crate::store::{self, Recording};
use crate::{media, whisper};

/// Running jobs: recording id → progress 0..1.
static JOBS: Mutex<Option<HashMap<String, f32>>> = Mutex::new(None);

fn set_progress(id: &str, p: Option<f32>) {
    let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    let map = jobs.get_or_insert_with(HashMap::new);
    match p {
        Some(p) => {
            map.insert(id.to_string(), p);
        }
        None => {
            map.remove(id);
        }
    }
}

/// The progress of a running job, if one runs for this recording.
pub fn progress(id: &str) -> Option<f32> {
    JOBS.lock().ok()?.as_ref()?.get(id).copied()
}

/// Whisper's language code from a locale (`it-IT` → `it`); empty = detect.
pub fn lang_code(raw: Option<&str>) -> Option<String> {
    let l = raw?.trim().split(['-', '_']).next()?.to_ascii_lowercase();
    (l.len() >= 2 && l.len() <= 3 && l.chars().all(|c| c.is_ascii_alphabetic())).then_some(l)
}


/// 16 kHz mono s16le for Whisper: decoded here, by ffmpeg when lite-audio
/// cannot (Opus in WebM or Ogg).
pub fn pcm_for(path: &std::path::Path) -> Result<Vec<u8>, String> {
    match crate::pcm::pcm16k_bytes(path) {
        Ok(p) => Ok(p),
        Err(e) if media::has_ffmpeg() => media::decode_pcm16k(path).map_err(|f| format!("{e}; {f}")),
        Err(e) => Err(e),
    }
}

/// Checks before a job: finished, and not already running.
pub fn can_start(rec: &Recording) -> Result<bool, AppError> {
    if rec.state != "ready" {
        return Err(AppError::BadRequest("the recording is not finished yet".into()));
    }
    Ok(progress(&rec.id).is_none())
}

/// Transcribes `rec` now (blocks for as long as Whisper takes) and stores
/// the result or the failure. `on_progress` gets 0..1 after each block.
pub fn run(db: &Db, uid: &str, rec: &Recording, lang: Option<String>, mut on_progress: impl FnMut(f32)) -> Result<(), AppError> {
    if !can_start(rec)? {
        return Ok(());
    }
    set_progress(&rec.id, Some(0.0));
    store::set_transcript_state(db, uid, &rec.id, "running", "")?;
    let id = rec.id.clone();
    let result = pcm_for(&PathBuf::from(&rec.path)).and_then(|pcm| {
        if !whisper::available() {
            return Err("the speech recognition service is not running or still starting; try again in a moment".to_string());
        }
        whisper::transcribe_pcm(&pcm, lang.as_deref(), |p| {
            set_progress(&id, Some(p));
            on_progress(p);
        })
    });
    let saved = match &result {
        Ok(words) => store::set_transcript(db, uid, &id, words, lang.as_deref().unwrap_or("")),
        Err(e) => store::set_transcript_state(db, uid, &id, "failed", e),
    };
    set_progress(&id, None);
    saved?;
    result.map(|_| ()).map_err(AppError::BadRequest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_become_whisper_codes() {
        assert_eq!(lang_code(Some("it-IT")).as_deref(), Some("it"));
        assert_eq!(lang_code(Some("EN")).as_deref(), Some("en"));
        assert_eq!(lang_code(Some("")), None);
        assert_eq!(lang_code(Some("auto")), None);
        assert_eq!(lang_code(None), None);
    }

    #[test]
    fn progress_is_tracked_per_recording() {
        set_progress("t1", Some(0.5));
        assert_eq!(progress("t1"), Some(0.5));
        set_progress("t1", None);
        assert_eq!(progress("t1"), None);
    }
}
