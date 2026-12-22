//! What the window and the assistant do to recordings, beyond plain reads:
//! start one, append its chunks, finish it, import a whole file, rename,
//! delete to the trash, trim, export. Routes and tools both call these, so
//! the two paths behave the same. Everything blocks: the window runs the
//! slow ones (trim, export, recovery) on a worker thread.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Value as Json};

use lite_compat::db::Db;
use lite_compat::errors::AppError;

use crate::files;
use crate::media;
use crate::store::{self, Recording};
use crate::transcript;

/// The largest single chunk accepted (a second of Opus is a few KB).
pub const MAX_CHUNK: usize = 8 * 1024 * 1024;
/// The largest whole file accepted by an import or an audio replacement.
pub const MAX_FILE: usize = 150 * 1024 * 1024;

fn blocking<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, AppError> {
    f().map_err(AppError::BadRequest)
}

fn is_flac(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("flac"))
}

/// The length of a file lite-audio can decode, from its header.
fn header_duration(p: &Path) -> Option<f64> {
    lite_audio::decode::Decoder::open_file(p).ok()?.duration.filter(|d| *d > 0.0)
}

/// The default title: "Recording 2026-12-05 14:03" (the window sends a
/// translated one; this is for imports and other callers).
pub fn default_title() -> String {
    format!("Recording {}", chrono::Local::now().format("%Y-%m-%d %H:%M"))
}

fn clean_title(t: Option<&str>) -> String {
    let t: String = t.unwrap_or("").trim().chars().filter(|c| !c.is_control()).take(120).collect();
    if t.is_empty() {
        default_title()
    } else {
        t
    }
}

fn file_size(p: &Path) -> i64 {
    std::fs::metadata(p).map(|m| m.len() as i64).unwrap_or(0)
}

/// Start a recording: an empty file in the recordings folder, a row in
/// state `recording`.
pub fn start(db: &Db, home: &Path, uid: &str, title: Option<&str>, mime: &str) -> Result<Recording, AppError> {
    let settings = store::settings(db, uid)?;
    let dir = files::ensure_dir(home, &settings.folder)?;
    let title = clean_title(title);
    let path = files::unique_path(&dir, &files::stem_for_title(&title), files::ext_for_mime(mime), None);
    std::fs::File::create(&path)?;
    let id = uuid::Uuid::new_v4().to_string();
    store::create(db, uid, &id, &title, &path.to_string_lossy(), &clean_mime(mime), "recording")
}

fn clean_mime(m: &str) -> String {
    let m = m.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if m.starts_with("audio/") && m.len() < 40 {
        m
    } else {
        "audio/webm".into()
    }
}

/// Append chunk `seq` (0-based). A chunk already written (a retried
/// upload) is acknowledged without writing it again; a gap is refused so
/// the client resends in order.
pub fn append_chunk(db: &Db, uid: &str, id: &str, seq: i64, elapsed: f64, bytes: &[u8]) -> Result<Json, AppError> {
    let rec = store::must_get(db, uid, id)?;
    if rec.state != "recording" {
        return Err(AppError::BadRequest("this recording is already closed".into()));
    }
    if seq < rec.chunks {
        return Ok(json!({ "chunks": rec.chunks, "duplicate": true }));
    }
    if seq > rec.chunks {
        return Err(AppError::BadRequest(format!("chunk {seq} arrived before chunk {}", rec.chunks)));
    }
    if bytes.len() > MAX_CHUNK {
        return Err(AppError::BadRequest("chunk too large".into()));
    }
    let path = PathBuf::from(&rec.path);
    let mut f = std::fs::OpenOptions::new().append(true).create(true).open(&path)?;
    f.write_all(bytes)?;
    // On disk before acknowledging: a crash after this loses nothing sent.
    let _ = f.sync_data();
    let size = file_size(&path);
    store::record_chunk(db, uid, id, rec.chunks + 1, size, elapsed.max(0.0))?;
    Ok(json!({ "chunks": rec.chunks + 1, "size": size }))
}

/// Tidy a closed file and read its true duration: a FLAC file a crash left
/// without its final header gets one; other formats are remuxed by ffmpeg
/// so they seek.
fn tidy(path: PathBuf, fallback: f64) -> (i64, f64) {
    let p = path;
    let probed = if is_flac(&p) {
        if crate::flac::needs_repair(&p) {
            match crate::pcm::decode_mono(&p) {
                Ok((pcm, rate)) => {
                    if let Err(e) = crate::flac::repair(&p, pcm.len() as u64, rate) {
                        eprintln!("recorder: could not repair {}: {e}", p.display());
                    }
                }
                Err(e) => eprintln!("recorder: could not read {}: {e}", p.display()),
            }
        }
        header_duration(&p)
    } else {
        if media::has_ffmpeg() {
            if let Err(e) = media::remux(&p) {
                eprintln!("recorder: could not tidy {}: {e}", p.display());
            }
        }
        media::probe_duration(&p).or_else(|| header_duration(&p))
    };
    (file_size(&p), probed.unwrap_or(fallback))
}

/// Close a recording: tidy the file, store its length and peaks.
pub fn finish(db: &Db, uid: &str, id: &str, duration: f64, peaks: Option<&Json>) -> Result<Recording, AppError> {
    let rec = store::must_get(db, uid, id)?;
    if rec.state == "ready" {
        return Ok(rec);
    }
    let peaks = peaks.and_then(transcript::clean_peaks);
    let path = PathBuf::from(&rec.path);
    let (size, dur) = tidy(path.clone(), duration.max(rec.duration));
    // No peaks from the caller (an import, a recovery): measured here.
    let peaks = peaks.or_else(|| crate::pcm::decode_mono(&path).ok().map(|(pcm, rate)| crate::pcm::peaks(&pcm, rate).to_string()));
    store::finish(db, uid, id, size, dur, peaks.as_deref())?;
    store::must_get(db, uid, id)
}

/// A whole file at once: a recording whose chunks could not be uploaded
/// (the window sends what it kept in memory), or audio from elsewhere.
#[allow(clippy::too_many_arguments)]
pub fn import(db: &Db, home: &Path, uid: &str, title: Option<&str>, mime: &str, bytes: Vec<u8>, duration: f64, peaks: Option<&Json>) -> Result<Recording, AppError> {
    if bytes.is_empty() {
        return Err(AppError::BadRequest("empty file".into()));
    }
    let rec = start(db, home, uid, title, mime)?;
    std::fs::write(&rec.path, &bytes)?;
    finish(db, uid, &rec.id, duration, peaks)
}

/// Rename: the title and the file with it (same folder, unique name).
pub fn rename(db: &Db, uid: &str, id: &str, title: &str) -> Result<Recording, AppError> {
    let rec = store::must_get(db, uid, id)?;
    let title = clean_title(Some(title));
    let old = PathBuf::from(&rec.path);
    let mut path = old.clone();
    if rec.state == "ready" && old.exists() {
        if let Some(dir) = old.parent() {
            let ext = old.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_else(|| "webm".into());
            let next = files::unique_path(dir, &files::stem_for_title(&title), &ext, Some(&old));
            if next != old && files::move_file(&old, &next).is_ok() {
                path = next;
            }
        }
    }
    store::set_title_path(db, uid, id, &title, &path.to_string_lossy())?;
    store::must_get(db, uid, id)
}

/// Delete: the file goes to the Files trash, the row goes.
pub fn delete(db: &Db, home: &Path, uid: &str, id: &str) -> Result<Json, AppError> {
    let rec = store::must_get(db, uid, id)?;
    let p = PathBuf::from(&rec.path);
    let trashed = if p.exists() { Some(files::move_to_trash(home, &p)?) } else { None };
    store::delete(db, uid, id)?;
    Ok(json!({ "id": rec.id, "title": rec.title, "deleted": true, "trash_path": trashed }))
}

fn check_range(rec: &Recording, start: f64, end: f64) -> Result<(f64, f64), AppError> {
    let dur = rec.duration;
    let start = start.max(0.0);
    let end = if end <= 0.0 || (dur > 0.0 && end > dur) { dur } else { end };
    if (end - start).is_nan() || end - start < 0.2 {
        return Err(AppError::BadRequest("the part to keep must be at least 0.2 s long".into()));
    }
    Ok((start, end))
}

/// Swap in a new audio file: the old one goes to the trash (so a trim can
/// be undone from Files), words and peaks are cut to the kept range.
#[allow(clippy::too_many_arguments)]
fn swap_audio(db: &Db, home: &Path, uid: &str, rec: &Recording, new_path: &Path, mime: &str, start: f64, end: f64, duration: Option<f64>) -> Result<Recording, AppError> {
    let old = PathBuf::from(&rec.path);
    let words = transcript::cut_words(&rec.word_list(), start, end);
    let peaks = transcript::cut_peaks(&rec.peaks, start, end);
    if old.exists() && old != new_path {
        files::move_to_trash(home, &old)?;
    }
    // Back under the recording's own name, now that it is free.
    let mut path = new_path.to_path_buf();
    if let (Some(dir), Some(ext)) = (new_path.parent(), new_path.extension()) {
        let fin = files::unique_path(dir, &files::stem_for_title(&rec.title), &ext.to_string_lossy(), None);
        if files::move_file(new_path, &fin).is_ok() {
            path = fin;
        }
    }
    let dur = duration.or_else(|| media::probe_duration(&path)).unwrap_or(end - start);
    store::replace_audio(db, uid, &rec.id, &path.to_string_lossy(), mime, file_size(&path), dur, &peaks, &words)?;
    store::must_get(db, uid, &rec.id)
}

fn work_path(rec: &Recording, ext: &str) -> Result<PathBuf, AppError> {
    let old = PathBuf::from(&rec.path);
    let dir = old.parent().ok_or_else(|| AppError::Internal("recording has no folder".into()))?;
    Ok(dir.join(format!(".{}.trim.{ext}", rec.id)))
}

/// Keep `[start, end]` (seconds): in memory for FLAC, else with ffmpeg.
pub fn trim(db: &Db, home: &Path, uid: &str, id: &str, start: f64, end: f64) -> Result<Recording, AppError> {
    let rec = store::must_get(db, uid, id)?;
    if rec.state != "ready" {
        return Err(AppError::BadRequest("the recording is not finished yet".into()));
    }
    let (start, end) = check_range(&rec, start, end)?;
    let old = PathBuf::from(&rec.path);
    let ext = old.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_else(|| "webm".into());
    // FLAC (Lite's own recordings), or anything lite-audio decodes when
    // there is no ffmpeg: cut in memory, sample exact, written as FLAC.
    if ext == "flac" || !media::has_ffmpeg() {
        let tmp = work_path(&rec, "flac")?;
        let len = crate::pcm::trim(&old, &tmp, start, end).map_err(|e| {
            if media::has_ffmpeg() {
                AppError::BadRequest(e)
            } else {
                AppError::BadRequest(format!("{e} (ffmpeg is not installed, so only FLAC, WAV, MP3, Ogg Vorbis and M4A can be trimmed)"))
            }
        })?;
        return swap_audio(db, home, uid, &rec, &tmp, "audio/flac", start, end, Some(len));
    }
    let tmp = work_path(&rec, &ext)?;
    let (src, dst) = (old.clone(), tmp.clone());
    blocking(move || media::trim(&src, &dst, start, end))?;
    swap_audio(db, home, uid, &rec, &tmp, &rec.mime, start, end, None)
}

/// The window trimmed in the browser (no ffmpeg) and sends the new audio.
#[allow(clippy::too_many_arguments)]
pub fn replace_audio(db: &Db, home: &Path, uid: &str, id: &str, mime: &str, bytes: &[u8], start: f64, end: f64, duration: f64) -> Result<Recording, AppError> {
    let rec = store::must_get(db, uid, id)?;
    if rec.state != "ready" {
        return Err(AppError::BadRequest("the recording is not finished yet".into()));
    }
    if bytes.is_empty() || bytes.len() > MAX_FILE {
        return Err(AppError::BadRequest("no audio, or too large".into()));
    }
    let (start, end) = check_range(&rec, start, end)?;
    let mime = clean_mime(mime);
    let tmp = work_path(&rec, files::ext_for_mime(&mime))?;
    std::fs::write(&tmp, bytes)?;
    swap_audio(db, home, uid, &rec, &tmp, &mime, start, end, (duration > 0.0).then_some(duration))
}

/// Copy (or convert) to a folder in home. Returns the home-relative path.
pub fn export(db: &Db, home: &Path, uid: &str, id: &str, format: Option<&str>, folder: Option<&str>) -> Result<Json, AppError> {
    let rec = store::must_get(db, uid, id)?;
    if rec.state != "ready" {
        return Err(AppError::BadRequest("the recording is not finished yet".into()));
    }
    let src = PathBuf::from(&rec.path);
    let cur = src.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_else(|| "webm".into());
    let fmt = format.map(|f| f.trim().trim_start_matches('.').to_ascii_lowercase()).filter(|f| !f.is_empty()).unwrap_or_else(|| cur.clone());
    if !media::FORMATS.contains(&fmt.as_str()) {
        return Err(AppError::BadRequest(format!("unknown format {fmt}: use one of {}", media::FORMATS.join(", "))));
    }
    let settings = store::settings(db, uid)?;
    let folder = files::clean_folder(folder.unwrap_or(&settings.export_folder), &settings.export_folder)?;
    let dir = files::ensure_dir(home, &folder)?;
    let dst = files::unique_path(&dir, &files::stem_for_title(&rec.title), &fmt, None);
    if fmt == cur {
        std::fs::copy(&src, &dst)?;
    } else {
        let (s, d) = (src.clone(), dst.clone());
        if media::has_ffmpeg() {
            blocking(move || media::convert(&s, &d))?;
        } else if fmt == "flac" || fmt == "wav" {
            let to_flac = fmt == "flac";
            // Lossless targets need no ffmpeg.
            blocking(move || {
                let (pcm, rate) = crate::pcm::decode_mono(&s)?;
                if to_flac {
                    crate::flac::write_file(&d, rate, &pcm).map(|_| ())
                } else {
                    crate::pcm::write_wav(&d, rate, &pcm)
                }
            })?;
        } else {
            return Err(AppError::BadRequest("converting to this format needs ffmpeg, which is not installed; export as FLAC or WAV instead".into()));
        }
    }
    let rel = files::rel_to_home(home, &dst).unwrap_or_else(|| dst.to_string_lossy().into_owned());
    let dir_rel = files::rel_to_home(home, &dir).unwrap_or_default();
    Ok(json!({ "id": rec.id, "title": rec.title, "format": fmt, "path": rel, "folder": dir_rel }))
}

/// Close recordings left open by a crash: what reached the disk is kept.
pub fn recover_stale(db: &Db, minutes: i64) -> usize {
    let stale = match store::stale_recordings(db, minutes) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("recorder: could not look for unfinished recordings: {e}");
            return 0;
        }
    };
    let mut n = 0;
    for (uid, rec) in stale {
        let path = PathBuf::from(&rec.path);
        if !path.exists() || file_size(&path) == 0 {
            let _ = store::delete(db, &uid, &rec.id);
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let (size, dur) = tidy(path, rec.duration);
        if store::finish(db, &uid, &rec.id, size, dur, None).is_ok() {
            n += 1;
        }
    }
    n
}
