//! Word-timed transcripts of media, from the service the user chose
//! ([`super::speech`]).
//!
//! ffmpeg decodes the voice track to 16 kHz mono; long sound goes out in
//! blocks with a little overlap, so a word cut by a block edge is heard whole
//! in the next one, and the overlap is de-duplicated. The result is cached
//! per file like the waveform. The window and the assistant's tools are two
//! processes: a running job leaves its progress beside the cache, for both.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::speech::{self, Service, OVERLAP_S};
use super::summary::Words;
use crate::Result;

fn cache_file(p: &Path) -> Option<PathBuf> {
    super::media::cache_key(p, "words")
}

pub fn cached(p: &Path) -> Option<Words> {
    serde_json::from_slice(&std::fs::read(cache_file(p)?).ok()?).ok()
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// `running`, `done` or `failed`.
    pub state: String,
    pub progress: f32,
    pub error: Option<String>,
    /// The process that listens.
    #[serde(default)]
    pub pid: u32,
}

/// The files this process is transcribing.
static JOBS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn note(p: &Path, s: &State) {
    let Some(f) = super::media::cache_key(p, "words-state") else { return };
    let _ = std::fs::create_dir_all(super::media::cache_dir());
    let tmp = f.with_extension(format!("words-state.{}", std::process::id()));
    if serde_json::to_vec(s).is_ok_and(|b| std::fs::write(&tmp, b).is_ok()) {
        let _ = std::fs::rename(tmp, f);
    }
}

pub fn state(p: &Path) -> Option<State> {
    if cached(p).is_some() {
        return Some(State { state: "done".into(), progress: 1.0, ..State::default() });
    }
    let s: State = serde_json::from_slice(&std::fs::read(super::media::cache_key(p, "words-state")?).ok()?).ok()?;
    // A job whose process is gone never ends.
    let dead = s.state == "running" && s.pid != std::process::id() && !Path::new(&format!("/proc/{}", s.pid)).exists();
    (!dead).then_some(s)
}

/// Transcribes `track` of `p` in the background (once). `changed` is called
/// as it goes on and when it ends.
pub fn start(service: Service, p: PathBuf, track: u32, lang: Option<String>, changed: impl Fn() + Send + 'static) {
    if cached(&p).is_some() || state(&p).is_some_and(|s| s.state == "running") {
        return;
    }
    {
        let mut jobs = JOBS.lock().unwrap_or_else(PoisonError::into_inner);
        if jobs.contains(&p) {
            return;
        }
        jobs.push(p.clone());
    }
    let running = |progress: f32| State { state: "running".into(), progress, error: None, pid: std::process::id() };
    note(&p, &running(0.0));
    let name = std::thread::Builder::new().name("capture-transcribe".into());
    let _ = name.spawn(move || {
        let mut told = Instant::now();
        let r = run(&service, &p, track, lang.as_deref(), &mut |f| {
            if told.elapsed() > Duration::from_millis(500) {
                told = Instant::now();
                note(&p, &running(f));
                changed();
            }
        });
        if let Err(e) = r {
            note(&p, &State { state: "failed".into(), error: Some(e.to_string()), ..State::default() });
        }
        JOBS.lock().unwrap_or_else(PoisonError::into_inner).retain(|j| *j != p);
        changed();
    });
}

/// How many transcriptions this process runs.
pub fn running() -> usize {
    JOBS.lock().unwrap_or_else(PoisonError::into_inner).len()
}

fn run(service: &Service, p: &Path, track: u32, lang: Option<&str>, progress: &mut dyn FnMut(f32)) -> Result<()> {
    let mut child = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(p)
        .args(["-map", &format!("0:a:{track}"), "-ac", "1", "-ar", &speech::RATE.to_string(), "-f", "s16le", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut pcm = Vec::new();
    child.stdout.take().ok_or("no sound")?.read_to_end(&mut pcm)?;
    let _ = child.wait();
    let words = speech::words(service, &pcm, lang, progress)?;
    store(p, &Words { lang: lang.unwrap_or("").to_string(), words })
}

/// Letters and digits only, lower case: how two hearings of a word compare.
fn norm(w: &str) -> String {
    w.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Append one block's words (block time) to `words` (media time). The
/// blocks overlap, so the start of a block repeats the end of the previous
/// one: a word is dropped when it starts before the last kept word ends, or
/// when, near the block's start, it repeats one of the last kept words or
/// the end of one (a word cut by the edge, heard as "sporti" after
/// "trasporti"). Whisper's times are least reliable at the start of a
/// block, so the text decides there, not only the clock.
pub(crate) fn merge_block(words: &mut Vec<(String, f64, f64)>, block: Vec<(String, f64, f64)>, off: f64) {
    let first_block = words.is_empty();
    let mut leading = true;
    for (w, a, b) in block {
        let (a, b) = (a + off, b + off);
        if words.last().is_some_and(|l| a < l.2 - 0.05) {
            continue;
        }
        if !first_block && leading && a < off + OVERLAP_S as f64 + 2.0 {
            let n = norm(&w);
            let repeats = !n.is_empty()
                && words
                    .iter()
                    .rev()
                    .take(3)
                    .any(|(lw, _, _)| norm(lw).ends_with(&n));
            if repeats {
                continue;
            }
        }
        leading = false;
        words.push((w, a, b));
    }
}

/// Keeps a transcript.
pub fn store(p: &Path, w: &Words) -> Result<()> {
    let f = cache_file(p).ok_or("no such file")?;
    std::fs::create_dir_all(super::media::cache_dir())?;
    std::fs::write(f, serde_json::to_vec(w)?)?;
    if let Some(s) = super::media::cache_key(p, "words-state") {
        let _ = std::fs::remove_file(s);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(t: &str, a: f64, b: f64) -> (String, f64, f64) {
        (t.into(), a, b)
    }

    #[test]
    fn a_word_cut_by_the_block_edge_is_kept_once() {
        // Block 1 heard "trasporti" whole at 30.0 s; block 2 (starting at
        // 30 s) heard its tail as "Sporti." with a late time.
        let mut words = vec![w(" e", 29.75, 30.01), w(" trasporti.", 30.01, 30.69)];
        merge_block(
            &mut words,
            vec![
                w(" Sporti.", 1.38, 2.14),
                w(" Nella", 2.6, 2.72),
                w(" seconda", 2.72, 3.22),
            ],
            30.0,
        );
        let text: Vec<&str> = words.iter().map(|x| x.0.trim()).collect();
        assert_eq!(text, ["e", "trasporti.", "Nella", "seconda"]);
    }

    #[test]
    fn the_first_block_and_new_words_are_kept() {
        let mut words = Vec::new();
        merge_block(
            &mut words,
            vec![w(" ciao", 0.1, 0.4), w(" ciao", 0.5, 0.8)],
            0.0,
        );
        assert_eq!(
            words.len(),
            2,
            "a repeated word in the first block is speech"
        );
        merge_block(&mut words, vec![w(" mondo", 0.3, 0.6)], 30.0);
        assert_eq!(words.last().unwrap().0, " mondo");
    }
}
