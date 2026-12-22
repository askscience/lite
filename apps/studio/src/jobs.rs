//! AI songs on their way. A song takes minutes and some services answer only
//! on the connection that asked, so each one is written by a process of its
//! own (`lite-studio --song-job <id>`) that outlives the window. What it is
//! doing is in `songs/<id>.json` in Studio's data folder: the request, who
//! writes it, the service's ticket (to take it up again after a restart),
//! how it ended. Never the key: that stays in `ai.json`.
//!
//! The song is saved as a WAV file in `Music/Generated/` and put on a new
//! track of its project: by the window when it is open, else right in the
//! saved project. A notification says so.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_ai::music::{self, Audio, Fail, Kind, Progress, Request, Step, Ticket};
use lite_studio_core::engine::{self, Made};
use lite_studio_core::{edit, files, store};
use lite_ui::i18n;
use serde::{Deserialize, Serialize};

use crate::{data_dir, home, open_db, APP, USER};

/// The program's flag for the writing process.
pub const FLAG: &str = "--song-job";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Queued,
    Running,
    /// The file is there, on no track yet.
    Done,
    Failed,
    /// The process ended without a word and there is nothing to ask again.
    Lost,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Job {
    pub id: String,
    pub state: State,
    pub request: Request,
    /// The saved setup that writes it, and its name to show.
    pub profile: String,
    pub who: String,
    pub model: String,
    pub local: bool,
    pub paid: bool,
    /// The project it is for.
    pub arrangement: String,
    /// Seconds since 1970.
    pub started: u64,
    pub pid: u32,
    pub ticket: Option<Ticket>,
    pub progress: Option<f32>,
    pub fail: Option<Fail>,
    /// The project takes the song's tempo.
    pub tempo: bool,
    /// The song, relative to the home folder; its length and tempo.
    pub path: String,
    pub seconds: f64,
    pub bpm: Option<f64>,
    /// The words sung, when the service wrote them.
    pub lyrics: String,
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn dir() -> PathBuf {
    data_dir().join("songs")
}

fn file(id: &str) -> PathBuf {
    dir().join(format!("{id}.json"))
}

impl Job {
    pub fn running(&self) -> bool {
        matches!(self.state, State::Queued | State::Running)
    }

    pub fn load(id: &str) -> Option<Job> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return None;
        }
        serde_json::from_slice(&std::fs::read(file(id)).ok()?).ok()
    }

    pub fn save(&self) -> std::io::Result<()> {
        lite_ai::paths::write_private(&file(&self.id), &serde_json::to_vec_pretty(self)?)
    }

    pub fn forget(&self) {
        let _ = std::fs::remove_file(file(&self.id));
        let _ = std::fs::remove_file(file(&self.id).with_extension("lock"));
    }

    /// The process writing it is there.
    fn alive(&self) -> bool {
        let Ok(line) = std::fs::read(format!("/proc/{}/cmdline", self.pid)) else { return false };
        let mut words = line.split(|b| *b == 0);
        self.pid > 1 && words.any(|w| w == FLAG.as_bytes()) && words.next() == Some(self.id.as_bytes())
    }

    /// Starts the process that writes it (or takes it up again).
    pub fn start(&mut self) -> Result<(), String> {
        use std::os::unix::process::CommandExt;
        self.save().map_err(|e| e.to_string())?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut c = std::process::Command::new(exe);
        c.arg(FLAG).arg(&self.id).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        // SAFETY: async-signal-safe. A session of its own: closing the
        // window's does not take it along.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = c.spawn().map_err(|e| e.to_string())?;
        self.pid = child.id();
        std::thread::spawn(move || child.wait());
        Ok(())
    }

    /// Asks the process to stop, and the service where it can be asked.
    pub fn stop(&self) {
        if self.alive() {
            // SAFETY: a plain signal to a process checked to be ours.
            unsafe { libc::kill(self.pid as i32, libc::SIGTERM) };
        }
    }

    pub fn made(&self) -> Made {
        let lyrics = if self.request.lyrics.is_empty() { &self.lyrics } else { &self.request.lyrics };
        Made { by: self.who.clone(), model: self.model.clone(), style: self.request.style.clone(), lyrics: lyrics.clone(), seed: self.request.seed }
    }

    pub fn title(&self) -> &str {
        match self.request.title.trim() {
            "" => i18n::t("plugin.studio.library.aiTag"),
            t => t,
        }
    }

    /// Puts the song on a new track of `a`. The place of its clip.
    pub fn put_in(&self, a: &mut engine::Arrangement, start: f64) -> usize {
        let i = edit::add_audio(a, &self.path, self.title(), start, self.bpm);
        if let Some(c) = a.clips.get_mut(i).and_then(|c| c.audio.as_mut()) {
            c.made = Some(self.made());
        }
        if let (true, Some(b)) = (self.tempo, self.bpm) {
            a.bpm = b.clamp(40.0, 240.0);
        }
        i
    }

    /// Puts it in its saved project, with no window open. False when the
    /// project is gone.
    pub fn put_in_saved(&self) -> Result<bool, String> {
        let db = open_db().ok_or("the database cannot be opened")?;
        let Some(row) = store::get_arrangement(&db, USER, &self.arrangement).map_err(|e| e.to_string())? else { return Ok(false) };
        let mut a = engine::parse_arrangement(&store::arr_full_json(&row))?;
        self.put_in(&mut a, 0.0);
        edit::fit_length(&mut a, &[(self.path.clone(), self.seconds)].into_iter().collect());
        let title = a.title.clone();
        store::update_arrangement(&db, &self.arrangement, USER, &title, &a).map_err(|e| e.to_string())
    }
}

/// The songs there are, the newest first. Those whose process is gone are
/// taken up again where the service still knows them, else lost.
pub fn list() -> Vec<Job> {
    let Ok(rd) = std::fs::read_dir(dir()) else { return Vec::new() };
    let mut v: Vec<Job> = rd.flatten().filter_map(|e| Job::load(e.file_name().to_str()?.strip_suffix(".json")?)).collect();
    for j in v.iter_mut().filter(|j| j.running() && now().saturating_sub(j.started) > 3) {
        if j.alive() {
            continue;
        }
        // It may have ended between the two looks.
        if let Some(n) = Job::load(&j.id).filter(|n| !n.running()) {
            *j = n;
        } else if j.ticket.is_none() || j.local || j.start().is_err() {
            j.state = State::Lost;
            let _ = j.save();
        }
    }
    v.sort_by_key(|j| std::cmp::Reverse(j.started));
    v
}

/* ── the writing process ────────────────────────────────────── */

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_term(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

/// `lite-studio --song-job <id>`: writes one song. The exit code.
pub fn run(id: &str) -> i32 {
    // SAFETY: the handler only stores to an atomic.
    unsafe { libc::signal(libc::SIGTERM, on_term as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    if Job::load(id).is_none() {
        return 2;
    }
    // One process a song, whoever started it twice.
    let Some(_lock) = lock(id) else { return 0 };
    let Some(mut job) = Job::load(id).filter(Job::running) else { return 0 };
    lite_ai::http::enable_https();
    job.pid = std::process::id();
    job.state = State::Running;
    let _ = job.save();
    let r = compose(&mut job).and_then(|a| keep_in(&home(), &a, job.title()).map(|(p, i)| (p, i, a.lyrics)).map_err(Fail::Other));
    match r {
        Ok((path, info, lyrics)) => {
            (job.seconds, job.bpm) = (info.duration, info.bpm);
            (job.path, job.lyrics, job.state, job.progress) = (path, lyrics, State::Done, None);
        }
        Err(Fail::Cancelled) => {
            job.forget();
            tell(&job);
            return 0;
        }
        Err(e) => (job.fail, job.state) = (Some(e), State::Failed),
    }
    let _ = job.save();
    if !tell(&job) && job.state == State::Done && job.put_in_saved() == Ok(true) {
        job.forget();
    }
    let (title, body) = match &job.fail {
        None => (i18n::tf("plugin.studio.ai.ready", &[("name", job.title())]), String::new()),
        Some(e) => (format!("{}: {}", i18n::t("plugin.studio.ai.failed"), job.title()), why(e)),
    };
    notify(&title, &body);
    i32::from(job.state != State::Done)
}

/// Held while the process lives.
fn lock(id: &str) -> Option<std::fs::File> {
    use std::os::fd::AsRawFd;
    let f = std::fs::File::create(file(id).with_extension("lock")).ok()?;
    // SAFETY: a descriptor this function owns.
    (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(f)
}

/// Tells the window that the song moved on. False without a window.
fn tell(job: &Job) -> bool {
    lite_ui::app::send(APP, &format!("song {}", job.id))
}

/// Why there is no song, in the user's words.
pub fn why(e: &Fail) -> String {
    let (key, reason) = e.message();
    i18n::tf(key, &[("reason", reason)])
}

/// Asks for the song on a thread of its own, writing down what happens. The
/// service may hold the connection for minutes, and a stop must not wait.
fn compose(job: &mut Job) -> Result<Audio, Fail> {
    let cfg = lite_ai::Config::load();
    let p = cfg.music.get(&job.profile).cloned().ok_or(Fail::Key)?;
    // It was asked for with this one: a setup changed since is another.
    if p.who() != job.who {
        return Err(Fail::Other(format!("{} -> {}", job.who, p.who())));
    }
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let (request, ticket, stop2) = (job.request.clone(), job.ticket.clone(), stop.clone());
    std::thread::spawn(move || {
        let steps = tx.clone();
        let r = music::open(&p).and_then(|mut s| {
            music::write(&mut *s, &request, ticket, &stop2, &mut |x| {
                let _ = steps.send(Err(x));
            })
        });
        let _ = tx.send(Ok(r));
    });
    let mut given_up: Option<Instant> = None;
    loop {
        if STOP.load(Ordering::SeqCst) && given_up.is_none() {
            stop.store(true, Ordering::SeqCst);
            given_up = Some(Instant::now());
        }
        // Without a ticket nobody can be told: the connection just ends. With
        // one, the service gets a moment to hear it.
        if given_up.is_some_and(|t| job.ticket.is_none() || t.elapsed() > Duration::from_secs(10)) {
            return Err(Fail::Cancelled);
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Ok(r)) => return r,
            Ok(Err(Step::Taken(t))) => {
                job.ticket = Some(t);
                let _ = job.save();
            }
            Ok(Err(Step::At(p))) => {
                let was = (job.state, job.progress);
                (job.state, job.progress) = match p {
                    Progress::Queued => (State::Queued, None),
                    Progress::Running(f) => (State::Running, f),
                    Progress::Ready => (State::Running, Some(1.0)),
                };
                if was != (job.state, job.progress) {
                    let _ = job.save();
                    tell(job);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(Fail::Other("it ended without an answer".into())),
        }
    }
}

/// Saves the sound as a WAV file the arranger can read. Its path, and what
/// it holds.
fn keep_in(home: &Path, a: &Audio, title: &str) -> Result<(String, files::AudioInfo), String> {
    const FOLDER: &str = "Music/Generated";
    let name = match files::slug(title) {
        s if s == "studio-mix" => "ai-song".to_string(),
        s => s,
    };
    let path = files::save_in(home, FOLDER, &name, &if a.ext == "wav" { a.bytes.clone() } else { to_wav(&a.bytes, a.ext)? })?;
    if let Ok(i) = files::audio_info(home, &path, 16) {
        return Ok((path, i));
    }
    // A kind of WAV Studio does not read: written again.
    let _ = std::fs::remove_file(home.join(&path));
    let path = files::save_in(home, FOLDER, &name, &to_wav(&a.bytes, a.ext)?)?;
    files::audio_info(home, &path, 16).map(|i| (path, i))
}

fn to_wav(bytes: &[u8], ext: &str) -> Result<Vec<u8>, String> {
    let mut bytes = bytes.to_vec();
    if ext == "wav" && bytes.len() > 8 {
        // Written while it was made, a file may not say how long it is.
        let n = (bytes.len() - 8).min(u32::MAX as usize) as u32;
        bytes[4..8].copy_from_slice(&n.to_le_bytes());
    }
    let mut d = lite_audio::decode::Decoder::open(Box::new(std::io::Cursor::new(bytes)), Some(ext))?;
    let mut pcm = Vec::new();
    while d.next(&mut pcm, 1.0)? {}
    if pcm.is_empty() {
        return Err("the sound file is empty".into());
    }
    let (n, rate) = (pcm.len() as u32 * 2, d.rate);
    let mut w = Vec::with_capacity(44 + pcm.len() * 2);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + n).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    for v in [1u16, 2] {
        w.extend_from_slice(&v.to_le_bytes());
    }
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 4).to_le_bytes());
    for v in [4u16, 16] {
        w.extend_from_slice(&v.to_le_bytes());
    }
    w.extend_from_slice(b"data");
    w.extend_from_slice(&n.to_le_bytes());
    pcm.iter().for_each(|s| w.extend_from_slice(&s.to_le_bytes()));
    Ok(w)
}

/// A desktop notification through `notify-send`, when there is one.
fn notify(title: &str, body: &str) {
    let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("notify-send").is_file()));
    if on_path {
        let _ = std::process::Command::new("notify-send").args(["-a", "Studio", "-i", "lite-studio", title, body]).status();
    }
}

/// The job of a request, for the profile in use. `Err`: a message key.
pub fn new_job(p: &music::MusicProfile, request: &Request, arrangement: &str) -> Result<Job, &'static str> {
    if let Some(m) = p.missing() {
        return Err(m);
    }
    let request = request.fitted(&p.caps());
    if request.style.is_empty() {
        return Err("plugin.studio.ai.needStyle");
    }
    Ok(Job {
        id: store::new_id(),
        request,
        profile: p.id.clone(),
        who: p.who(),
        model: p.model().to_string(),
        local: p.kind == Kind::Local,
        paid: p.is_paid(),
        arrangement: arrangement.to_string(),
        started: now(),
        ..Job::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone() -> Vec<i16> {
        (0..44_100).flat_map(|i| [((i as f32 * 0.06).sin() * 8000.0) as i16; 2]).collect()
    }

    fn wav_of(pcm: &[i16]) -> Vec<u8> {
        let mut w = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
        w.extend_from_slice(&44_100u32.to_le_bytes());
        w.extend_from_slice(&176_400u32.to_le_bytes());
        w.extend_from_slice(&[4, 0, 16, 0]);
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(pcm.len() as u32 * 2).to_le_bytes());
        pcm.iter().for_each(|s| w.extend_from_slice(&s.to_le_bytes()));
        w
    }

    #[test]
    fn a_song_becomes_a_wav_file_studio_reads() {
        let d = tempfile::tempdir().unwrap();
        let wav = wav_of(&tone());
        // Decoded and written again it is the same sound.
        let pcm = |w: &[u8]| w[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>();
        let (new, old) = (pcm(&to_wav(&wav, "wav").unwrap()), pcm(&wav));
        assert_eq!(new.len(), old.len());
        assert!(new.iter().zip(&old).all(|(a, b)| (a - b).abs() <= 1));
        let a = Audio::new(wav, String::new()).unwrap();
        assert_eq!(keep_in(d.path(), &a, "Blue Night!").unwrap().0, "Music/Generated/blue-night.wav");
        assert_eq!(keep_in(d.path(), &a, "Blue Night!").unwrap().0, "Music/Generated/blue-night-2.wav");
        assert_eq!(keep_in(d.path(), &a, "夜").unwrap().0, "Music/Generated/ai-song.wav");
        let i = files::audio_info(d.path(), "Music/Generated/blue-night.wav", 16).unwrap();
        assert!((i.duration - 1.0).abs() < 1e-6);
        let bad = Audio { bytes: b"RIFF....WAVE nothing".to_vec(), ext: "wav", lyrics: String::new() };
        assert!(keep_in(d.path(), &bad, "x").is_err());
        assert!(!d.path().join("Music/Generated/x.wav").exists());
    }

    #[test]
    fn a_song_lands_on_a_new_track_with_its_prompt() {
        let j = Job { who: "Mureka".into(), path: "Music/Generated/x.wav".into(), lyrics: "written by it".into(), request: Request { title: "X".into(), style: "slow blues".into(), ..Default::default() }, ..Default::default() };
        let mut a = edit::blank("P");
        let i = j.put_in(&mut a, 8.0);
        assert_eq!((a.tracks.len(), a.tracks[0].kind.as_str(), a.clips[i].start), (1, "audio", 8.0));
        // Saved and read again it is still there.
        let v = serde_json::to_value(&a).unwrap();
        let back = engine::parse_arrangement(&v).unwrap();
        let made = back.clips[i].audio.as_ref().unwrap().made.clone().unwrap();
        assert_eq!((made.by.as_str(), made.style.as_str(), made.lyrics.as_str()), ("Mureka", "slow blues", "written by it"));
    }

    #[test]
    fn a_job_file_is_named_by_a_plain_id() {
        assert!(Job::load("../../etc/passwd").is_none() && Job::load("").is_none());
        // This process is no song's.
        assert!(!Job { id: "a".into(), pid: std::process::id(), ..Default::default() }.alive());
    }
}
