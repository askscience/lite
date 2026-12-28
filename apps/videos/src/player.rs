//! The player page: the engine, the picture and overlay subsurfaces, the
//! controls, subtitles, the queue and the bookkeeping (resume points, play
//! counts, YouTube's learning).
//!
//! In a window the page is a header (Back, the title), the stage (black,
//! the picture's subsurface on it) and the control bar, painted by the
//! window. In full screen the stage is the whole window: the control bar
//! goes on the overlay subsurface over the picture and hides after a few
//! seconds of playing. Subtitles are always on the overlay, which is sized
//! to what it shows (a band at the bottom) and unmapped when empty, so the
//! compositor blends nothing over most frames. A menu of the player (speed,
//! subtitles) is drawn on the overlay too, which then covers the stage.
//!
//! Where a video comes from is settled on a short thread (`resolve`): a
//! file is probed, a stream probed at its URL, a YouTube video asked to
//! yt-dlp. The answer comes back through a channel and a byte on a socket.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_ui::button::{IconButton, KEY_SMALL};
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::menu::{ContextMenu, Entry, Item as MItem};
use lite_ui::tiny_skia::Color;
use lite_ui::video::{self, VideoView};
use lite_ui::{i18n, icon, rgba, theme, widgets, Canvas, Text, Weight, R};
use lite_videos_core::discover::youtube;
use lite_videos_core::library::{self, Item};
use lite_videos_core::subs::{self, Cue};
use lite_videos_core::{store, ytdlp};

use crate::engine::{self, Engine, Input, Source, State};
use crate::{t, USER};

pub const HEADER: f32 = lite_ui::top::H;
pub const BAR_H: f32 = 78.0;
pub const SKIP_S: f64 = 10.0;
const HIDE_AFTER: Duration = Duration::from_millis(2800);
const SAVE_EVERY: Duration = Duration::from_secs(10);
const COUNT_AFTER_S: f64 = 20.0;
pub const SPEEDS: [f32; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
/// The subtitle band's share of the stage.
const SUB_BAND: f32 = 0.30;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PHit {
    Close,
    Play,
    Back10,
    Fwd10,
    Prev,
    Next,
    Seek,
    Mute,
    Volume,
    Subs,
    Speed,
    Full,
    Stage,
    /// The floating player: its picture and title.
    Mini,
    MiniClose,
}

impl PHit {
    pub fn label(self, p: &Player) -> String {
        let n = SKIP_S.to_string();
        match self {
            PHit::Close => t("plugin.videos.action.back").into(),
            PHit::MiniClose => t("plugin.videos.action.closePlayer").into(),
            PHit::Play => t(if p.playing() { "plugin.videos.action.pause" } else { "plugin.videos.action.play" }).into(),
            PHit::Back10 => i18n::tf("plugin.videos.action.back10", &[("n", &n)]),
            PHit::Fwd10 => i18n::tf("plugin.videos.action.forward10", &[("n", &n)]),
            PHit::Prev => t("plugin.videos.action.previous").into(),
            PHit::Next => t("plugin.videos.action.next").into(),
            PHit::Seek => t("plugin.videos.player.seek").into(),
            PHit::Mute => t(if p.muted { "plugin.videos.action.unmute" } else { "plugin.videos.action.mute" }).into(),
            PHit::Volume => t("plugin.videos.player.volume").into(),
            PHit::Subs => t("plugin.videos.player.subtitles").into(),
            PHit::Speed => t("plugin.videos.player.speed").into(),
            PHit::Full => t(if p.lay.full { "plugin.videos.action.exitFullscreen" } else { "plugin.videos.action.fullscreen" }).into(),
            PHit::Stage => String::new(),
            PHit::Mini => p.title(),
        }
    }
}

/// A subtitle track to offer.
#[derive(Clone, Debug)]
pub struct Track {
    pub label: String,
    pub lang: String,
    pub from: TrackFrom,
}

#[derive(Clone, Debug)]
pub enum TrackFrom {
    File(std::path::PathBuf),
    /// A text stream inside the video file (`0:s:N`).
    Embedded(std::path::PathBuf, i64),
    Url(String),
}

/// What the resolving thread answers.
enum Msg {
    Ready(u64, Box<Source>, Vec<Track>),
    /// yt-dlp is being downloaded first.
    Fetching(u64),
    Failed(u64, String),
    Cues(u64, Vec<Cue>),
}

#[derive(Default, Debug, Clone)]
pub struct PLay {
    pub full: bool,
    pub compact: bool,
    pub header: R,
    pub stage: R,
    pub bar: R,
    pub progress: R,
    pub volume: R,
    pub buttons: Vec<(R, PHit)>,
    pub time: R,
    pub title: R,
}

/// A player menu (speed, subtitles), in overlay coordinates (the stage).
pub enum PMenu {
    Speed(ContextMenu),
    Subs(ContextMenu),
}

impl PMenu {
    pub fn menu(&self) -> &ContextMenu {
        match self {
            PMenu::Speed(m) | PMenu::Subs(m) => m,
        }
    }

    pub fn menu_mut(&mut self) -> &mut ContextMenu {
        match self {
            PMenu::Speed(m) | PMenu::Subs(m) => m,
        }
    }
}

pub struct Player {
    pub items: Vec<Item>,
    pub index: usize,
    pub engine: Option<Engine>,
    pub view: Option<VideoView>,
    pub st: engine::Status,
    pub resolving: bool,
    pub error: Option<String>,
    /// What the wait is for, under the spinner.
    note: Option<String>,
    /// The next start is a second try: YouTube refused the first addresses.
    again: bool,
    /// This video had its second try.
    tried: bool,
    ticket: u64,
    sub_ticket: u64,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    wake: UnixStream,
    tell: UnixStream,
    pub volume: f32,
    pub muted: bool,
    pub speed: f32,
    pub tracks: Vec<Track>,
    pub sub_on: Option<usize>,
    pub sub_lang: String,
    pub cues: Vec<Cue>,
    pub cue: Option<usize>,
    pub controls_until: Option<Instant>,
    last_save: Instant,
    counted: bool,
    pub seek_drag: Option<f32>,
    pub vol_drag: bool,
    pub lay: PLay,
    pub menu: Option<PMenu>,
    /// The overlay as last laid out: its rect and what it showed.
    over_key: Option<(R, Option<usize>, bool, bool)>,
    /// Played as a YouTube video: what the ranker learnt from.
    pub youtube_next: Vec<youtube::VideoResult>,
    start_at: f64,
    /// It floats in a corner while the pages are browsed (`mini.rs`).
    pub mini: bool,
    pub corner: crate::mini::Corner,
    pub hold: Option<crate::mini::Hold>,
    /// A menu or a dialog lies over the floating box: no picture there.
    pub covered: bool,
}

pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The tallest picture a stream is asked for on this machine.
pub fn max_height() -> u32 {
    if lite_hw::machine().tier == lite_hw::Tier::Minimal {
        480
    } else {
        1080
    }
}

/// Whether ffmpeg says the server refused the address.
fn refused(error: &str) -> bool {
    ["403", "410", "404"].iter().any(|c| error.contains(&format!("Server returned {c}")) || error.contains(&format!("HTTP error {c}")))
}

use lite_video::ffprobe;

/// Where `it` plays from, and its subtitle tracks (blocking: a probe or yt-dlp).
fn resolve(it: &Item, sub_lang: &str, again: bool) -> Result<(Source, Vec<Track>), String> {
    let mut tracks = Vec::new();
    if it.source == "youtube" {
        let r = ytdlp::resolve(&youtube::watch_url(&it.source_id), max_height(), sub_lang, again)?;
        for (lang, name, url) in &r.subtitles {
            tracks.push(Track { label: name.clone(), lang: lang.clone(), from: TrackFrom::Url(url.clone()) });
        }
        let conv = |s: &ytdlp::Stream| Input { url: s.url.clone(), headers: s.headers.clone() };
        let audio = r.audio.as_ref().map(conv);
        let mut src = Source { video: conv(&r.video), has_audio: true, has_video: r.width > 0 || r.audio.is_some(), width: r.width, height: r.height, fps: r.fps, duration: r.duration, audio };
        if src.width == 0 {
            // A muxed format yt-dlp gave no size for: ask ffprobe.
            if let Some(p) = engine::probe(&ffprobe(), &src.video) {
                src.width = p.width;
                src.height = p.height;
                src.fps = p.fps;
                src.has_video = p.has_video;
                src.has_audio = p.has_audio || src.audio.is_some();
            }
        }
        return Ok((src, tracks));
    }
    let input = if it.is_stream() {
        let url = lite_videos_core::discover::safe_https(&it.remote_url).ok_or_else(|| t("plugin.videos.discover.unavailable").to_string())?;
        if !it.captions_url.is_empty() {
            tracks.push(Track { label: t("plugin.videos.player.captions").into(), lang: "en".into(), from: TrackFrom::Url(it.captions_url.clone()) });
        }
        Input::new(url)
    } else {
        let path = Path::new(&it.path);
        for s in library::sidecar_subs(path) {
            let name = s["name"].as_str().unwrap_or("");
            let lang = s["lang"].as_str().unwrap_or("").to_string();
            let label = if lang.is_empty() { i18n::tf("plugin.videos.player.track", &[("n", &(tracks.len() + 1).to_string())]) } else { lang.clone() };
            if let Some(dir) = path.parent() {
                tracks.push(Track { label, lang: subs::lang_of(name).max(lang), from: TrackFrom::File(dir.join(name)) });
            }
        }
        for s in &it.subs {
            let label = if !s.title.is_empty() { s.title.clone() } else if !s.language.is_empty() { s.language.clone() } else { i18n::tf("plugin.videos.player.track", &[("n", &(tracks.len() + 1).to_string())]) };
            tracks.push(Track { label, lang: s.language.clone(), from: TrackFrom::Embedded(path.to_path_buf(), s.index) });
        }
        Input::new(it.path.clone())
    };
    let mut src = engine::probe(&ffprobe(), &input).ok_or_else(|| t("plugin.videos.player.failed").to_string())?;
    if src.duration <= 0.0 && it.duration_ms > 0 {
        src.duration = it.duration_ms as f64 / 1000.0;
    }
    Ok((src, tracks))
}

/// A track's cues (blocking: a file, ffmpeg or the network).
fn load_track(tr: &Track) -> Vec<Cue> {
    let text = match &tr.from {
        TrackFrom::File(p) => std::fs::read(p).ok().map(|b| String::from_utf8_lossy(&b).into_owned()),
        TrackFrom::Embedded(p, n) => std::process::Command::new(std::env::var("LITE_FFMPEG").unwrap_or_else(|_| "ffmpeg".into()))
            .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-i"])
            .arg(p)
            .args(["-map", &format!("0:s:{n}"), "-f", "webvtt", "pipe:1"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()),
        TrackFrom::Url(u) => lite_audio::http::get(u, 0, false).ok().and_then(|r| r.bytes(4 << 20).ok()).map(|b| String::from_utf8_lossy(&b).into_owned()),
    };
    text.map(|t| subs::parse(&t)).unwrap_or_default()
}

impl Player {
    pub fn new(volume: f32, sub_lang: String) -> Player {
        let (wake, tell) = UnixStream::pair().expect("socket pair");
        wake.set_nonblocking(true).ok();
        let (tx, rx) = channel();
        Player {
            items: Vec::new(),
            index: 0,
            engine: None,
            view: None,
            st: engine::Status::default(),
            resolving: false,
            error: None,
            note: None,
            again: false,
            tried: false,
            ticket: 0,
            sub_ticket: 0,
            tx,
            rx,
            wake,
            tell,
            volume,
            muted: false,
            speed: 1.0,
            tracks: Vec::new(),
            sub_on: None,
            sub_lang,
            cues: Vec::new(),
            cue: None,
            controls_until: None,
            last_save: Instant::now(),
            counted: false,
            seek_drag: None,
            vol_drag: false,
            lay: PLay::default(),
            menu: None,
            over_key: None,
            youtube_next: Vec::new(),
            start_at: 0.0,
            mini: false,
            corner: Default::default(),
            hold: None,
            covered: false,
        }
    }

    pub fn active(&self) -> bool {
        !self.items.is_empty()
    }

    pub fn current(&self) -> Option<&Item> {
        self.items.get(self.index)
    }

    pub fn playing(&self) -> bool {
        matches!(self.st.state, State::Playing | State::Loading) && !self.paused_wanted()
    }

    fn paused_wanted(&self) -> bool {
        self.st.state == State::Paused
    }

    pub fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = vec![self.wake.as_fd()];
        if let Some(e) = &self.engine {
            v.push(e.fd());
        }
        v
    }

    /// Makes the subsurfaces and the engine for window surface `wl`.
    pub fn attach(&mut self, wl: &lite_ui::wayland_client::protocol::wl_surface::WlSurface, scale: f32, fractional: bool) {
        if self.view.is_some() {
            return;
        }
        match VideoView::new(wl, scale, fractional) {
            Ok(mut v) => {
                if let Some(target) = v.target() {
                    let e = Engine::new(target, engine::Options::detect());
                    e.set_volume(if self.muted { 0.0 } else { self.volume });
                    self.engine = Some(e);
                }
                self.view = Some(v);
            }
            Err(e) => eprintln!("lite-videos: no video surface: {e}"),
        }
    }

    pub fn title(&self) -> String {
        self.current().map(crate::model::video_title).unwrap_or_default()
    }

    pub fn subtitle(&self) -> String {
        let Some(i) = self.current() else { return String::new() };
        if !i.show.is_empty() {
            let ep = crate::model::episode_label(i);
            return if ep.is_empty() { i.show.clone() } else { format!("{} · {ep}", i.show) };
        }
        i.author.clone()
    }

    /// Starts `items[index]`, at `start` seconds (else its resume point).
    pub fn open(&mut self, items: Vec<Item>, index: usize, start: Option<f64>) {
        self.items = items;
        self.index = index.min(self.items.len().saturating_sub(1));
        self.start_current(start);
    }

    fn start_current(&mut self, start: Option<f64>) {
        let Some(it) = self.current().cloned() else { return };
        if let Some(e) = &self.engine {
            e.stop();
        }
        if let Some(v) = self.view.as_mut() {
            v.clear();
        }
        self.ticket += 1;
        let again = std::mem::take(&mut self.again);
        self.tried = again;
        self.resolving = true;
        self.error = None;
        self.note = None;
        self.st = engine::Status { state: State::Loading, duration: it.duration_ms as f64 / 1000.0, ..Default::default() };
        self.tracks.clear();
        self.sub_on = None;
        self.cues.clear();
        self.cue = None;
        self.counted = false;
        self.speed = 1.0;
        self.youtube_next.clear();
        self.start_at = start.unwrap_or(it.resume_ms() as f64 / 1000.0);
        self.show_controls();
        let (tx, ticket, lang) = (self.tx.clone(), self.ticket, self.sub_lang.clone());
        let tell = self.tell.try_clone().ok();
        engine::mark("player opens");
        let _ = std::thread::Builder::new().name("resolve".into()).spawn(move || {
            let mut tell = tell;
            // The first YouTube video brings yt-dlp along.
            let ready = if it.source == "youtube" && ytdlp::locate().is_none() {
                let _ = tx.send(Msg::Fetching(ticket));
                if let Some(s) = &mut tell {
                    let _ = s.write_all(b"1");
                }
                ytdlp::ensure().map_err(|e| {
                    eprintln!("lite-videos: yt-dlp: {e}");
                    t("plugin.videos.youtube.toolFailed").to_string()
                })
            } else {
                Ok(())
            };
            let r = ready.and_then(|_| resolve(&it, &lang, again));
            engine::mark("probed");
            let msg = match r {
                Ok((src, tracks)) => Msg::Ready(ticket, Box::new(src), tracks),
                Err(e) => Msg::Failed(ticket, e),
            };
            let _ = tx.send(msg);
            if let Some(mut s) = tell {
                let _ = s.write_all(b"1");
            }
        });
    }

    /// Handles what the threads and the engine sent. True when the page
    /// should be repainted.
    pub fn take(&mut self, db: &Db) -> bool {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        let mut changed = false;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Fetching(id) if id == self.ticket => {
                    self.note = Some(t("plugin.videos.youtube.working").into());
                    changed = true;
                }
                Msg::Ready(t, src, tracks) if t == self.ticket => {
                    self.resolving = false;
                    self.note = None;
                    self.tracks = tracks;
                    if let Some(e) = &self.engine {
                        e.set_volume(if self.muted { 0.0 } else { self.volume });
                        e.open(*src, self.start_at);
                    }
                    // The subtitles of the language last picked come back by themselves.
                    if !self.sub_lang.is_empty() {
                        if let Some(i) = self.tracks.iter().position(|tr| tr.lang == self.sub_lang || tr.lang.starts_with(&format!("{}-", self.sub_lang))) {
                            self.set_subs(Some(i));
                        }
                    }
                    changed = true;
                }
                Msg::Failed(t, e) if t == self.ticket => {
                    self.resolving = false;
                    self.note = None;
                    self.error = Some(e);
                    self.st.state = State::Error;
                    changed = true;
                }
                Msg::Cues(t, cues) if t == self.sub_ticket => {
                    self.cues = cues;
                    self.cue = None;
                    changed = true;
                }
                _ => {}
            }
        }
        if let Some(e) = &self.engine {
            e.drain();
            let mut st = e.status();
            // The engine, stopped, still tells of the last video: while the
            // next one resolves, or failed before it opened, this one shows.
            if self.resolving {
                st = engine::Status { state: State::Loading, duration: self.st.duration, ..Default::default() };
            } else if self.error.is_some() && st.state == State::Idle {
                st = engine::Status { state: State::Error, duration: self.st.duration, ..Default::default() };
            }
            if st.state != self.st.state || st.size != self.st.size {
                changed = true;
            }
            let was = self.st.state;
            self.st = st;
            // YouTube refuses an address now and then, or when it has grown old
            // in a pause: new ones are asked for, once, and it goes on from there.
            if self.st.state == State::Error && self.error.is_none() && !self.tried && refused(&self.st.error) && self.current().is_some_and(|i| i.source == "youtube") {
                let at = if self.st.position > 0.0 { self.st.position } else { self.start_at };
                self.again = true;
                self.start_current(Some(at));
                return true;
            }
            if self.st.state == State::Error && self.error.is_none() {
                self.error = Some(if self.st.error.is_empty() { t("plugin.videos.player.failed").into() } else if refused(&self.st.error) { t("plugin.videos.discover.unavailable").into() } else { self.st.error.clone() });
            }
            if was != State::Paused && self.st.state == State::Paused {
                self.save(db);
            }
        }
        changed
    }

    /// The position shown (a seek being dragged shows where it would go).
    pub fn position(&self) -> f64 {
        match self.seek_drag {
            Some(f) => f as f64 * self.duration(),
            None => self.st.position,
        }
    }

    pub fn duration(&self) -> f64 {
        let d = self.st.duration;
        if d > 0.0 {
            d
        } else {
            self.current().map_or(0.0, |i| i.duration_ms as f64 / 1000.0)
        }
    }

    pub fn toggle(&mut self, db: &Db) {
        let Some(e) = &self.engine else { return };
        match self.st.state {
            State::Playing | State::Loading => {
                e.pause();
                self.save(db);
            }
            State::Paused => e.play(),
            State::Ended => {
                self.start_at = 0.0;
                self.start_current(Some(0.0));
            }
            State::Error => self.start_current(None),
            State::Idle => {}
        }
        self.show_controls();
    }

    pub fn play(&mut self) {
        if let Some(e) = &self.engine {
            e.play();
        }
    }

    pub fn pause(&mut self, db: &Db) {
        if let Some(e) = &self.engine {
            e.pause();
        }
        self.save(db);
    }

    pub fn seek(&mut self, s: f64) {
        let d = self.duration();
        let s = if d > 0.0 { s.clamp(0.0, (d - 0.25).max(0.0)) } else { s.max(0.0) };
        if let Some(e) = &self.engine {
            e.seek(s);
        }
        self.st.position = s;
        self.cue = None;
        self.show_controls();
    }

    pub fn skip(&mut self, d: f64) {
        let p = self.st.position + d;
        self.seek(p);
    }

    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.0);
        self.muted = self.volume == 0.0 && self.muted;
        if let Some(e) = &self.engine {
            e.set_volume(if self.muted { 0.0 } else { self.volume });
        }
    }

    pub fn set_muted(&mut self, on: bool) {
        self.muted = on;
        if let Some(e) = &self.engine {
            e.set_volume(if on { 0.0 } else { self.volume });
        }
    }

    pub fn set_speed(&mut self, s: f32) {
        self.speed = s.clamp(0.25, 3.0);
        if let Some(e) = &self.engine {
            e.set_speed(self.speed);
        }
    }

    /// Turns subtitle track `i` on (`None`: off).
    pub fn set_subs(&mut self, i: Option<usize>) {
        self.sub_on = i.filter(|&i| i < self.tracks.len());
        self.sub_ticket += 1;
        self.cues.clear();
        self.cue = None;
        if let Some(i) = self.sub_on {
            let tr = self.tracks[i].clone();
            if !tr.lang.is_empty() {
                self.sub_lang = tr.lang.split('-').next().unwrap_or("").to_string();
            }
            let (tx, ticket) = (self.tx.clone(), self.sub_ticket);
            let tell = self.tell.try_clone().ok();
            let _ = std::thread::Builder::new().name("subtitles".into()).spawn(move || {
                let _ = tx.send(Msg::Cues(ticket, load_track(&tr)));
                if let Some(mut s) = tell {
                    let _ = s.write_all(b"1");
                }
            });
        } else {
            self.sub_lang.clear();
        }
    }

    /// The next subtitle track (the `c` key): off after the last.
    pub fn cycle_subs(&mut self) {
        let next = match self.sub_on {
            None if !self.tracks.is_empty() => Some(0),
            Some(i) if i + 1 < self.tracks.len() => Some(i + 1),
            _ => None,
        };
        self.set_subs(next);
    }

    pub fn has_next(&self) -> bool {
        self.index + 1 < self.items.len()
    }

    pub fn has_prev(&self) -> bool {
        self.index > 0
    }

    pub fn next(&mut self, db: &Db) -> bool {
        self.save(db);
        if self.has_next() {
            self.index += 1;
            self.start_current(None);
            return true;
        }
        false
    }

    pub fn prev(&mut self, db: &Db) {
        self.save(db);
        // Past the first seconds, Previous starts this one again.
        if self.st.position > 5.0 || !self.has_prev() {
            self.seek(0.0);
            return;
        }
        self.index -= 1;
        self.start_current(None);
    }

    /// Saves where the user is (and counts a play once).
    pub fn save(&mut self, db: &Db) {
        let Some(it) = self.current() else { return };
        let (id, dur) = (it.id.clone(), self.duration());
        let pos = self.st.position;
        if pos <= 0.0 || matches!(self.st.state, State::Idle | State::Error) && !self.counted {
            return;
        }
        self.last_save = Instant::now();
        if let Ok(true) = library::progress(db, USER, &id, (pos * 1000.0) as i64, (dur * 1000.0) as i64) {
            // Watched: it leaves Watch later.
            if let Ok(later) = store::later_id(db, USER) {
                let _ = store::remove_video(db, USER, &later, &id);
            }
        }
    }

    pub fn stop(&mut self, db: &Db) {
        self.save(db);
        if let Some(e) = &self.engine {
            e.stop();
        }
        if let Some(v) = self.view.as_mut() {
            v.place(None);
            v.place_overlay(None, 1.0);
            v.clear();
        }
        self.over_key = None;
        self.menu = None;
        self.mini = false;
        self.hold = None;
        self.covered = false;
        self.items.clear();
        self.ticket += 1;
        self.resolving = false;
        self.error = None;
        self.note = None;
        self.st = engine::Status::default();
    }

    /// Bookkeeping while it plays: the resume point every few seconds, a
    /// play counted after 20 s (or half a short video), the cue shown.
    /// Returns what to repaint: the progress, the overlay.
    pub fn tick(&mut self, db: &Db) -> (bool, bool) {
        if !self.active() {
            return (false, false);
        }
        if let Some(e) = &self.engine {
            let st = e.status();
            self.st.position = st.position;
            self.st.shown = st.shown;
            self.st.dropped = st.dropped;
        }
        let playing = self.st.state == State::Playing;
        if playing && self.last_save.elapsed() >= SAVE_EVERY {
            self.save(db);
        }
        if playing && !self.counted {
            let d = self.duration();
            if self.st.position >= COUNT_AFTER_S.min(if d > 0.0 { d / 2.0 } else { COUNT_AFTER_S }) {
                self.counted = true;
                if let Some(it) = self.current() {
                    let _ = library::played(db, USER, &it.id);
                }
            }
        }
        let cue = if self.sub_on.is_some() { subs::at(&self.cues, self.st.position) } else { None };
        let cue_changed = cue != self.cue;
        self.cue = cue;
        let mut over = cue_changed;
        if let Some(u) = self.controls_until {
            if Instant::now() >= u && playing && self.seek_drag.is_none() && !self.vol_drag && self.menu.is_none() {
                self.controls_until = None;
                over = true;
            }
        }
        (playing, over)
    }

    /// When the loop should next wake for the player.
    pub fn wake_in(&self, progress_every: Duration) -> Option<Duration> {
        if !self.active() {
            return None;
        }
        let mut w: Option<Duration> = None;
        let mut min = |d: Duration| w = Some(w.map_or(d, |x: Duration| x.min(d)));
        if self.st.state == State::Playing {
            if self.controls_shown() {
                min(progress_every);
            }
            if self.sub_on.is_some() {
                let next = subs::next_change(&self.cues, self.st.position).map(|t| ((t - self.st.position) / self.speed.max(0.25) as f64).max(0.02));
                min(Duration::from_secs_f64(next.unwrap_or(1.0).min(1.0)));
            }
            min(SAVE_EVERY);
            if let Some(u) = self.controls_until {
                min(u.saturating_duration_since(Instant::now()).max(Duration::from_millis(10)));
            }
        }
        w
    }

    pub fn show_controls(&mut self) {
        self.controls_until = Some(Instant::now() + HIDE_AFTER);
    }

    /// Whether the control bar shows: always in a window; in full screen
    /// while the pointer moved lately, paused, or a menu is open.
    pub fn controls_shown(&self) -> bool {
        !self.lay.full || self.controls_until.is_some() || self.st.state != State::Playing || self.menu.is_some() || self.seek_drag.is_some()
    }

    // ---------- layout ----------

    /// Lays the page out in a `w` x `h` window (card coordinates).
    pub fn layout(&mut self, text: &Text, w: f32, h: f32, full: bool) {
        let compact = lite_ui::compact::is_compact(w);
        let mut l = PLay { full, compact, ..PLay::default() };
        if full {
            l.stage = (0.0, 0.0, w, h);
            l.bar = (0.0, h - BAR_H, w, BAR_H);
        } else {
            l.header = (0.0, 0.0, w, HEADER);
            l.bar = (0.0, h - BAR_H, w, BAR_H);
            l.stage = (0.0, HEADER, w, (h - HEADER - BAR_H).max(1.0));
        }
        let b = l.bar;
        l.progress = (b.0 + 16.0, b.1 + 4.0, (b.2 - 32.0).max(10.0), 12.0);
        let cy = b.1 + 46.0;
        let sq = |x: f32| (x, cy - 17.0, 34.0, 34.0);
        let mut x = b.0 + 12.0;
        let push = |l: &mut PLay, x: &mut f32, h: PHit| {
            l.buttons.push((sq(*x), h));
            *x += 36.0;
        };
        if self.items.len() > 1 && !compact {
            push(&mut l, &mut x, PHit::Prev);
        }
        // The key button, as in the player bar of Music.
        l.buttons.push(((x + 4.0, cy - KEY_SMALL / 2.0, KEY_SMALL, KEY_SMALL), PHit::Play));
        x += KEY_SMALL + 10.0;
        if self.items.len() > 1 && !compact {
            push(&mut l, &mut x, PHit::Next);
        }
        push(&mut l, &mut x, PHit::Back10);
        push(&mut l, &mut x, PHit::Fwd10);
        let tw = text.width("00:00:00 / 00:00:00", 12.0, Weight::Regular).ceil() + 8.0;
        l.time = (x + 6.0, cy - 10.0, tw, 20.0);
        x += tw + 12.0;
        // From the right: full screen, speed, subtitles, volume, mute.
        let mut rx = b.0 + b.2 - 12.0 - 34.0;
        let rpush = |l: &mut PLay, rx: &mut f32, h: PHit| {
            l.buttons.push((sq(*rx), h));
            *rx -= 36.0;
        };
        rpush(&mut l, &mut rx, PHit::Full);
        rpush(&mut l, &mut rx, PHit::Speed);
        rpush(&mut l, &mut rx, PHit::Subs);
        if !compact {
            let vw = 90.0;
            l.volume = (rx + 34.0 - vw, cy - 10.0, vw, 20.0);
            rx -= vw + 4.0;
            rpush(&mut l, &mut rx, PHit::Mute);
        }
        l.title = (x, cy - 12.0, (rx + 34.0 - x - 8.0).max(0.0), 24.0);
        if !full {
            l.buttons.push(((lite_ui::chrome::INSET - 4.0, (HEADER - 34.0) / 2.0, 34.0, 34.0), PHit::Close));
        }
        self.lay = l;
    }

    /// The window's hit zones of the page. A later zone wins: the stage comes first, since
    /// in full screen it lies under the control bar.
    pub fn hits(&self) -> Vec<(R, PHit)> {
        if self.mini {
            let mut v = vec![(self.lay.bar, PHit::Mini)];
            v.extend(self.lay.buttons.iter().copied());
            return v;
        }
        let mut v = vec![(self.lay.stage, PHit::Stage)];
        if self.controls_shown() {
            v.extend(self.lay.buttons.iter().copied());
            v.push(((self.lay.progress.0 - 6.0, self.lay.progress.1 - 4.0, self.lay.progress.2 + 12.0, self.lay.progress.3 + 8.0), PHit::Seek));
            if self.lay.volume.2 > 0.0 {
                v.push((self.lay.volume, PHit::Volume));
            }
        }
        v
    }

    /// Places the picture (in the parent surface: `margin` added) and the
    /// overlay. Returns whether the window must commit (a subsurface moved).
    pub fn place(&mut self, text: &Text, margin: f32, scale: f32) -> bool {
        let covered = self.mini && self.covered;
        let over = self.overlay_rect(text).filter(|_| !covered).map(|r| (r.0 + margin, r.1 + margin, r.2, r.3));
        let key = over.map(|r| (r, self.cue, self.controls_shown() && self.lay.full, self.menu.is_some()));
        let Some(v) = self.view.as_mut() else { return false };
        let s = self.lay.stage;
        let moved_before = v.rect();
        let place = (s.0 + margin, s.1 + margin, s.2, s.3);
        let pic = (!covered && self.st.size.0 > 0 && self.st.state != State::Error).then(|| {
            let r = video::fit(place, self.st.size.0, self.st.size.1);
            // The floating box was made for the video: no hairline beside it.
            if self.mini && place.2 - r.2 < 3.0 && place.3 - r.3 < 3.0 { place } else { r }
        });
        v.place(pic);
        let mut moved = moved_before != v.rect();
        if key != self.over_key {
            let old_at = v.overlay_rect().map(|r| (r.0, r.1));
            v.place_overlay(over, scale);
            v.mark_overlay_all();
            moved |= old_at != over.map(|r| (r.0, r.1));
            self.over_key = key;
        }
        moved
    }

    /// The overlay's place in window coordinates, when it shows anything.
    pub fn overlay_rect(&self, text: &Text) -> Option<R> {
        let s = self.lay.stage;
        if self.menu.is_some() {
            return Some(s);
        }
        let bar = self.lay.full && self.controls_shown();
        let sub_h = self.cue.map(|i| self.sub_height(text, &self.cues[i].text));
        let h = match (bar, sub_h) {
            (true, Some(sh)) => BAR_H + sh,
            (true, None) => BAR_H,
            (false, Some(sh)) => sh,
            (false, None) => return None,
        };
        let h = h.min(s.3);
        Some((s.0, s.1 + s.3 - h, s.2, h))
    }

    fn sub_size(&self) -> f32 {
        if self.mini {
            return 12.0;
        }
        (self.lay.stage.3 * 0.05).clamp(15.0, 34.0).round()
    }

    fn sub_height(&self, text: &Text, s: &str) -> f32 {
        let size = self.sub_size();
        let mut lines = Vec::new();
        let mut n = 0;
        for l in s.lines() {
            text.wrap(l, size, Weight::Medium, self.lay.stage.2 * 0.8, &mut lines);
            n += lines.len().max(1);
        }
        ((n as f32) * size * 1.3 + size * 1.6).min(self.lay.stage.3 * SUB_BAND.max(0.5))
    }

    // ---------- painting ----------

    /// The window's part: header, black stage, the bar (not in full screen).
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, hover: &dyn Fn(PHit) -> f32) {
        let th = theme::current();
        let l = &self.lay;
        if !l.full {
            // The window body once (it fills the whole canvas), then the stage.
            lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        }
        fill_rect(cv, l.stage.0, l.stage.1, l.stage.2, l.stage.3, Color::BLACK);
        if !l.full {
            let hr = l.header;
            if cv.visible(hr.0, hr.1, hr.2, hr.3) {
                let x = lite_ui::chrome::INSET + 40.0;
                let room = (hr.2 - x - 16.0).max(10.0);
                let sub = self.subtitle();
                if sub.is_empty() {
                    text.draw_fit(cv, &self.title(), x, 32.0, 15.0, Weight::Bold, th.color("palette.text"), room);
                } else {
                    text.draw_fit(cv, &self.title(), x, 24.0, 14.0, Weight::Bold, th.color("palette.text"), room);
                    text.draw_fit(cv, &sub, x, 41.0, 12.0, Weight::Regular, th.color("palette.muted"), room);
                }
                if let Some((r, _)) = l.buttons.iter().find(|(_, h)| *h == PHit::Close) {
                    IconButton::new("ui/arrow-left").size(18.0).paint(cv, *r, hover(PHit::Close));
                }
            }
            let br = l.bar;
            if cv.visible(br.0, br.1, br.2, br.3) {
                self.paint_bar(cv, text, (0.0, 0.0), false, hover);
            }
        }
        // While loading or failed: a word over the stage (no picture there yet).
        let s = l.stage;
        if self.st.size.0 == 0 || self.st.state == State::Error {
            let cy = s.1 + s.3 / 2.0;
            let white = rgba(235, 238, 245, 1.0);
            if let Some(e) = &self.error {
                icon::draw(cv, "ui/warning", s.0 + s.2 / 2.0, cy - 18.0, 28.0, white);
                let msg = text.fit(e, 14.0, Weight::Medium, s.2 - 40.0);
                text.draw_center(cv, &msg, s.0 + s.2 / 2.0, cy + 20.0, 14.0, Weight::Medium, white);
            } else if self.st.state == State::Loading || self.resolving {
                lite_ui::feedback::spinner(cv, s.0 + s.2 / 2.0, cy, 28.0, 0.0, white);
                if let Some(n) = &self.note {
                    let msg = text.fit(n, 14.0, Weight::Medium, s.2 - 40.0);
                    text.draw_center(cv, &msg, s.0 + s.2 / 2.0, cy + 40.0, 14.0, Weight::Medium, white);
                }
            }
        }
    }

    /// The control bar at its layout place shifted by `-o` (the overlay's
    /// origin in full screen), on a dark veil when `veil`.
    pub fn paint_bar(&self, cv: &mut Canvas, text: &mut Text, o: (f32, f32), veil: bool, hover: &dyn Fn(PHit) -> f32) {
        let th = theme::current();
        let l = &self.lay;
        let sh = |r: R| (r.0 - o.0, r.1 - o.1, r.2, r.3);
        let b = sh(l.bar);
        let (fg, muted, acc) = if veil { (rgba(245, 246, 250, 1.0), rgba(200, 204, 214, 1.0), th.color("palette.accent")) } else { (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent")) };
        if veil {
            // A soft dark gradient under the controls.
            let steps = 8;
            for i in 0..steps {
                let a = 0.62 * (i as f32 + 1.0) / steps as f32;
                let y = b.1 - 24.0 + (b.3 + 24.0) * i as f32 / steps as f32;
                fill_rect(cv, b.0, y, b.2, (b.3 + 24.0) / steps as f32 + 1.0, rgba(0, 0, 0, a * 0.5));
            }
        }
        // Progress.
        let p = sh(l.progress);
        let d = self.duration();
        let frac = if d > 0.0 { (self.position() / d).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let cy = p.1 + p.3 / 2.0;
        let track = if veil { rgba(255, 255, 255, 0.28) } else { th.color("control.slider_track") };
        fill_rrect(cv, p.0, cy - 2.0, p.2, 4.0, 2.0, track);
        if frac > 0.0 {
            fill_rrect(cv, p.0, cy - 2.0, p.2 * frac, 4.0, 2.0, acc);
        }
        let hv = hover(PHit::Seek);
        if hv > 0.0 || self.seek_drag.is_some() {
            lite_ui::canvas::fill_circle(cv, p.0 + p.2 * frac, cy, 6.0, acc);
        }
        for (r, h) in &l.buttons {
            if *h == PHit::Close {
                continue;
            }
            let r = sh(*r);
            let (name, on) = match h {
                PHit::Play => (if self.playing() { "ui/pause" } else { "ui/play" }, false),
                PHit::Back10 => ("ui/rotate-left", false),
                PHit::Fwd10 => ("ui/rotate-right", false),
                PHit::Prev => ("ui/skip-previous", false),
                PHit::Next => ("ui/skip-next", false),
                PHit::Mute => (if self.muted || self.volume == 0.0 { "hud/volume-muted" } else { "ui/volume" }, false),
                PHit::Subs => ("ui/subtitles", self.sub_on.is_some()),
                PHit::Speed => ("ui/speed", (self.speed - 1.0).abs() > 0.01),
                PHit::Full => (if l.full { "ui/compress" } else { "ui/expand" }, false),
                _ => continue,
            };
            if *h == PHit::Play {
                IconButton::new(name).key().paint(cv, r, hover(*h));
                continue;
            }
            let disabled = (*h == PHit::Subs && self.tracks.is_empty()) || (*h == PHit::Next && !self.has_next());
            let b = IconButton::new(name).size(18.0).color(fg).active(on);
            b.strength(if veil { 0.22 } else { 0.10 }).disabled(disabled && !on).paint(cv, r, hover(*h));
        }
        let tr = sh(l.time);
        let label = if d > 0.0 { format!("{} / {}", clock(self.position()), clock(d)) } else { clock(self.position()) };
        text.draw(cv, &label, tr.0, tr.1 + 14.0, 12.0, Weight::Regular, muted);
        let ti = sh(l.title);
        if ti.2 > 40.0 && l.full {
            text.draw_fit(cv, &self.title(), ti.0, ti.1 + 16.0, 13.0, Weight::Medium, fg, ti.2);
        }
        if l.volume.2 > 0.0 {
            let v = sh(l.volume);
            widgets::slider(cv, v.0 + 8.0, v.0 + v.2 - 8.0, v.1 + v.3 / 2.0, if self.muted { 0.0 } else { self.volume }, true);
        }
    }

    /// Paints the overlay (its own coordinates: `origin` is its place in
    /// the window).
    pub fn paint_overlay(&self, cv: &mut Canvas, text: &mut Text, origin: (f32, f32), hover: &dyn Fn(PHit) -> f32) {
        let l = &self.lay;
        let bar = l.full && self.controls_shown();
        if bar {
            self.paint_bar(cv, text, origin, true, hover);
        }
        if let Some(i) = self.cue {
            let Some(c) = self.cues.get(i) else { return };
            let size = self.sub_size();
            let s = l.stage;
            let bottom = if bar { l.bar.1 } else { s.1 + s.3 } - origin.1 - size * 0.8;
            let mut rows: Vec<String> = Vec::new();
            let mut ranges = Vec::new();
            for line in c.text.lines() {
                text.wrap(line, size, Weight::Medium, s.2 * 0.8, &mut ranges);
                for (a, b) in &ranges {
                    rows.push(line[*a..*b].trim().to_string());
                }
            }
            let lh = (size * 1.3).round();
            let cx = s.0 + s.2 / 2.0 - origin.0;
            let mut y = bottom - lh * (rows.len() as f32 - 1.0);
            for r in &rows {
                let w = text.width(r, size, Weight::Medium);
                fill_rrect(cv, cx - w / 2.0 - 8.0, y - size * 1.0, w + 16.0, lh + 2.0, 4.0, rgba(0, 0, 0, 0.62));
                text.draw_center(cv, r, cx, y, size, Weight::Medium, rgba(255, 255, 255, 1.0));
                y += lh;
            }
        }
        if let Some(m) = &self.menu {
            m.menu().paint(cv, text);
        }
    }

    /// The speed or subtitles menu, opened from its button (overlay coordinates).
    pub fn open_menu(&mut self, text: &Text, which: PHit) {
        let Some((r, _)) = self.lay.buttons.iter().find(|(_, h)| *h == which).copied() else { return };
        let s = self.lay.stage;
        let anchor = (r.0 - s.0, (r.1 - s.1).min(s.3 - 8.0), r.2, 8.0);
        let bounds = (s.2, s.3);
        self.menu = match which {
            PHit::Speed => {
                let entries = SPEEDS
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let label = if (*v - 1.0).abs() < 0.01 { t("plugin.videos.player.normalSpeed").to_string() } else { format!("{v}×") };
                        Entry::Item(MItem { id: i as u32, label, checked: (self.speed - v).abs() < 0.01, ..MItem::default() })
                    })
                    .collect();
                let mut e = vec![Entry::Heading(t("plugin.videos.player.speed").into())];
                e.extend::<Vec<Entry>>(entries);
                Some(PMenu::Speed(ContextMenu::open(text, e, anchor, bounds)))
            }
            PHit::Subs => {
                let mut e = vec![Entry::Heading(t("plugin.videos.player.subtitles").into())];
                e.push(Entry::Item(MItem { id: 0, label: t("plugin.videos.player.subsOff").into(), checked: self.sub_on.is_none(), ..MItem::default() }));
                for (i, tr) in self.tracks.iter().enumerate() {
                    e.push(Entry::Item(MItem { id: i as u32 + 1, label: tr.label.clone(), checked: self.sub_on == Some(i), ..MItem::default() }));
                }
                Some(PMenu::Subs(ContextMenu::open(text, e, anchor, bounds)))
            }
            _ => None,
        };
    }

    /// A press while a player menu is open (window coordinates). True when
    /// the menu took it.
    pub fn menu_click(&mut self, text: &Text, x: f32, y: f32) -> bool {
        let s = self.lay.stage;
        let Some(m) = self.menu.as_mut() else { return false };
        let c = m.menu_mut().click(text, x - s.0, y - s.1);
        match c {
            lite_ui::menu::Click::Item(id) => {
                let which = std::mem::replace(&mut self.menu, None);
                match which {
                    Some(PMenu::Speed(_)) => self.set_speed(SPEEDS.get(id as usize).copied().unwrap_or(1.0)),
                    Some(PMenu::Subs(_)) => self.set_subs(id.checked_sub(1).map(|i| i as usize)),
                    None => {}
                }
            }
            lite_ui::menu::Click::Inside => {}
            lite_ui::menu::Click::Outside => self.menu = None,
        }
        true
    }

    /// Pointer motion over an open menu (window coordinates): whether it
    /// changed.
    pub fn menu_hover(&mut self, text: &Text, x: f32, y: f32) -> bool {
        let s = self.lay.stage;
        match self.menu.as_mut() {
            Some(m) => m.menu_mut().pointer(text, x - s.0, y - s.1),
            None => false,
        }
    }

    /// The wheel over an open menu (window coordinates): whether it scrolled.
    pub fn menu_wheel(&mut self, x: f32, y: f32, dy: f32) -> bool {
        let s = self.lay.stage;
        self.menu.as_mut().is_some_and(|m| m.menu_mut().scroll(x - s.0, y - s.1, dy))
    }

    /// The overlay needs painting (its damage was left for a free buffer).
    pub fn draw_overlay(&mut self, text: &mut Text, margin: f32, hover: &dyn Fn(PHit) -> f32) {
        let Some(v) = self.view.as_mut() else { return };
        let Some(r) = v.overlay_rect() else { return };
        if !v.overlay_dirty() {
            return;
        }
        let origin = (r.0 - margin, r.1 - margin);
        let mut view = self.view.take();
        if let Some(v) = view.as_mut() {
            v.draw_overlay(|cv| self.paint_overlay(cv, text, origin, hover));
        }
        self.view = view;
    }

    /// Marks the progress and time (window or overlay) for repainting.
    pub fn progress_areas(&self) -> Vec<R> {
        let l = &self.lay;
        vec![(l.progress.0 - 8.0, l.progress.1 - 4.0, l.progress.2 + 16.0, l.progress.3 + 8.0), l.time]
    }

    pub fn mark_overlay(&mut self, r: R, margin: f32) {
        if let Some(v) = self.view.as_mut() {
            if let Some(o) = v.overlay_rect() {
                v.mark_overlay((r.0 + margin - o.0, r.1 + margin - o.1, r.2, r.3));
            }
        }
    }

    pub fn mark_overlay_all(&mut self) {
        if let Some(v) = self.view.as_mut() {
            v.mark_overlay_all();
        }
    }

    /// What the player reports (the MCP server's `videos_now_playing`).
    pub fn state_json(&self) -> serde_json::Value {
        let it = self.current();
        serde_json::json!({
            "playing": self.st.state == State::Playing,
            "state": format!("{:?}", self.st.state).to_lowercase(),
            "id": it.map(|i| i.id.clone()),
            "title": self.title(),
            "show": it.map(|i| i.show.clone()).unwrap_or_default(),
            "source": it.map(|i| i.source.clone()).unwrap_or_default(),
            "position_s": (self.st.position * 10.0).round() / 10.0,
            "duration_s": (self.duration() * 10.0).round() / 10.0,
            "volume": (self.volume * 100.0).round(),
            "muted": self.muted,
            "speed": self.speed,
            "fullscreen": self.lay.full,
            "floating": self.mini,
            "subtitles": self.sub_on.and_then(|i| self.tracks.get(i)).map(|t| t.label.clone()),
            "queue": self.items.len(),
            "index": self.index,
            // For measurements: frames shown and dropped since this video opened.
            "frames": { "shown": self.st.shown, "dropped": self.st.dropped },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_address_is_told_from_other_errors() {
        assert!(refused("Error opening input files: Server returned 403 Forbidden (access denied)"));
        assert!(refused("HTTP error 403 Forbidden"));
        assert!(!refused("Invalid data found when processing input"));
        assert!(!refused("No such file or directory: /v/403.mkv"));
    }
}
