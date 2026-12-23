//! The video engine: ffmpeg decodes, Lite shows and plays. Videos plays with it,
//! and Files in its preview.
//!
//! One ffmpeg child per playback (a new one on each seek or speed change)
//! reads the file or the stream(s) and writes two pipes: raw `bgr0` frames
//! at a constant rate on stdout, 16-bit stereo PCM at the sound card's rate
//! on fd 3. The engine thread reads the frames straight into the
//! [`FrameTarget`]'s shared-memory buffers (no copy on our side: `read`
//! fills the buffer the compositor then shows) and presents each when the
//! audio clock reaches it; an audio thread writes the PCM to a
//! [`lite_audio::sink`] and keeps the clock: what the card has played, from
//! the frames written minus the sink's delay. Without sound the clock is the
//! wall clock.
//!
//! Pausing stops reading: ffmpeg blocks on its full pipes, the sink pauses,
//! nothing runs, and the engine's thread sleeps until it is told something.
//! Late frames are dropped (not shown) so the picture keeps up
//! with the sound on a slow machine; frames the compositor has not asked for
//! (the window hidden) are dropped too.
//!
//! The engine thread wakes the window through a pipe ([`Engine::fd`]) when
//! the state changes (loading, playing, paused, ended, an error); the
//! position is read from [`Engine::status`] when the window wants it.

use std::collections::VecDeque;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lite_audio::sink::{self, Sink, Spec};
use lite_ui::video::FrameTarget;

/// About this much sound waits in the sink.
const AUDIO_BUFFER_MS: u32 = 200;
/// Frames read ahead are kept for at least this long (the sink's buffer must
/// fit in it, or ffmpeg, blocked on the full picture pipe, starves the sound).
const LOOKAHEAD_S: f64 = 0.35;
/// The most memory the frame buffers take, by tier.
const BUFFER_BYTES_SMALL: usize = 24 << 20;
const BUFFER_BYTES: usize = 96 << 20;
/// A frame this late is dropped.
const LATE_S: f64 = 0.040;
/// Frames rates above this are halved (the netbook cannot show more).
const MAX_FPS_SMALL: f64 = 30.0;
const MAX_FPS: f64 = 60.0;

/// Quarters of a second the engine still looks for buffers coming back after it
/// paused or stopped; then it sleeps.
const IDLE_TURNS: u32 = 8;

/// One input of ffmpeg: a file or a URL, with the HTTP headers a source wants.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Input {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

impl Input {
    pub fn new(url: impl Into<String>) -> Input {
        Input { url: url.into(), headers: Vec::new() }
    }

    fn remote(&self) -> bool {
        self.url.starts_with("http://") || self.url.starts_with("https://")
    }
}

/// What to play: one input with both streams, or a picture and a sound
/// input apart (YouTube's DASH formats).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Source {
    pub video: Input,
    pub audio: Option<Input>,
    /// What the probe or the extractor said (0: unknown).
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: f64,
    pub has_audio: bool,
    pub has_video: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Idle,
    Loading,
    Playing,
    Paused,
    Ended,
    Error,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub state: State,
    /// Seconds into the video.
    pub position: f64,
    pub duration: f64,
    /// The picture's size, once known.
    pub size: (u32, u32),
    pub error: String,
    /// Frames shown and dropped since the last open (for measurements).
    pub shown: u64,
    pub dropped: u64,
    /// Whether the picture is decoded by the GPU.
    pub hardware: bool,
}

enum Cmd {
    Open(Box<Source>, f64),
    Play,
    Pause,
    Seek(f64),
    Speed(f32),
    Stop,
    Quit,
}

/// The engine; dropped, it stops ffmpeg and its threads.
pub struct Engine {
    tx: Sender<Cmd>,
    status: Arc<Mutex<Status>>,
    wake_r: OwnedFd,
    volume: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

/// How the engine decodes and where sound goes.
#[derive(Clone, Debug)]
pub struct Options {
    pub ffmpeg: String,
    /// A VA-API render node, when the GPU decodes.
    pub vaapi: Option<String>,
    pub audio: Spec,
    /// The netbook's tier: fewer, smaller buffers, 30 frames a second.
    pub small: bool,
    /// The largest picture decoded (device pixels of the screen): a bigger
    /// video is scaled down by ffmpeg once.
    pub max_size: (u32, u32),
}

/// The ffmpeg and ffprobe programs (`LITE_FFMPEG`, `LITE_FFPROBE`).
pub fn ffmpeg() -> String {
    std::env::var("LITE_FFMPEG").unwrap_or_else(|_| "ffmpeg".into())
}

pub fn ffprobe() -> String {
    std::env::var("LITE_FFPROBE").unwrap_or_else(|_| "ffprobe".into())
}

impl Options {
    pub fn detect() -> Options {
        let small = lite_hw::machine().tier == lite_hw::Tier::Minimal;
        Options {
            ffmpeg: ffmpeg(),
            vaapi: vaapi_node(),
            audio: Spec::from_env(),
            small,
            max_size: if small { (1280, 720) } else { (3840, 2160) },
        }
    }
}

/// The render node a VA-API decoder runs on: the integrated Intel or AMD
/// GPU first (it shares the memory the frames come back to and keeps a
/// discrete card asleep). `LITE_VIDEOS_HWDEC=0` turns it off.
pub fn vaapi_node() -> Option<String> {
    if std::env::var("LITE_VIDEOS_HWDEC").is_ok_and(|v| v == "0" || v == "off") {
        return None;
    }
    let mut nodes: Vec<(u8, String)> = Vec::new();
    for e in std::fs::read_dir("/sys/class/drm").ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with("renderD") {
            continue;
        }
        let driver = std::fs::read_link(e.path().join("device/driver")).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
        let rank = match driver.as_str() {
            "i915" | "xe" => 0,
            "amdgpu" | "radeon" => {
                // An APU's GPU (no own memory) before a discrete card.
                let vram = std::fs::read_to_string(e.path().join("device/mem_info_vram_total")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
                if vram <= 1 << 30 {
                    1
                } else {
                    2
                }
            }
            "nouveau" => 3,
            _ => continue,
        };
        nodes.push((rank, format!("/dev/dri/{name}")));
    }
    nodes.sort();
    nodes.into_iter().next().map(|(_, n)| n)
}

impl Engine {
    pub fn new(target: FrameTarget, opts: Options) -> Engine {
        let (r, w) = pipe();
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let volume = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let st = status.clone();
        let vol = volume.clone();
        let thread = std::thread::Builder::new()
            .name("video".into())
            .spawn(move || {
                let mut e = Runner { rx, status: st, wake: w, opts, target, volume: vol, play: None, speed: 1.0 };
                e.run();
            })
            .ok();
        Engine { tx, status, wake_r: r, volume, thread }
    }

    /// Readable when the state changed: read it empty with [`Engine::drain`].
    pub fn fd(&self) -> std::os::fd::BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.wake_r.as_fd()
    }

    pub fn drain(&self) {
        let mut b = [0u8; 64];
        // SAFETY: reading our own non-blocking pipe into a local buffer.
        while unsafe { libc::read(self.wake_r.as_raw_fd(), b.as_mut_ptr().cast(), b.len()) } > 0 {}
    }

    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn open(&self, src: Source, start: f64) {
        let _ = self.tx.send(Cmd::Open(Box::new(src), start.max(0.0)));
    }

    pub fn play(&self) {
        let _ = self.tx.send(Cmd::Play);
    }

    pub fn pause(&self) {
        let _ = self.tx.send(Cmd::Pause);
    }

    pub fn seek(&self, s: f64) {
        let _ = self.tx.send(Cmd::Seek(s.max(0.0)));
    }

    pub fn set_speed(&self, s: f32) {
        let _ = self.tx.send(Cmd::Speed(s.clamp(0.25, 3.0)));
    }

    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Stop);
    }

    /// 0 to 1 (muted is 0): heard after the sink's buffer.
    pub fn set_volume(&self, v: f32) {
        self.volume.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// `LITE_VIDEOS_TRACE=1`: ffmpeg's command lines and the frame counts on stderr.
pub fn trace() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("LITE_VIDEOS_TRACE").is_some())
}

/// When the process started (the first call: `main` makes it).
pub fn started() -> Instant {
    static T: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *T.get_or_init(Instant::now)
}

/// With `LITE_VIDEOS_TRACE`: a step of the way to the first frame, in
/// milliseconds since the process started.
pub fn mark(step: &str) {
    if trace() {
        eprintln!("lite-videos: {:>6} ms {step}", started().elapsed().as_millis());
    }
}

fn pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0; 2];
    // SAFETY: pipe2 fills the two descriptors we own from here on.
    unsafe {
        libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK);
        (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
    }
}

fn set_nonblocking(fd: RawFd, on: bool) {
    // SAFETY: fcntl on a descriptor we own.
    unsafe {
        let fl = libc::fcntl(fd, libc::F_GETFL);
        let fl = if on { fl | libc::O_NONBLOCK } else { fl & !libc::O_NONBLOCK };
        libc::fcntl(fd, libc::F_SETFL, fl);
    }
}

/// A frame of the picture pipe in fewer reads (the kernel's default pipe
/// holds 64 KB; an unprivileged process may ask for up to 1 MB).
fn widen_pipe(fd: RawFd) {
    // SAFETY: fcntl on a descriptor we own; failure leaves the default.
    unsafe {
        libc::fcntl(fd, libc::F_SETPIPE_SZ, 1 << 20);
    }
}

/// The audio clock, in output seconds (media seconds divided by the speed).
#[derive(Default)]
struct Clock {
    /// What the card has played, and when that was read.
    heard: Option<(f64, Instant)>,
    /// Without sound: when output time 0 was, on the wall clock.
    wall: Option<Instant>,
    /// Output time when paused.
    held: Option<f64>,
}

impl Clock {
    fn now(&self) -> f64 {
        if let Some(h) = self.held {
            return h;
        }
        if let Some((t, at)) = self.heard {
            // Between the sink's updates the sound goes on at its pace (but
            // never more than its buffer past the last reading).
            return t + at.elapsed().as_secs_f64().min(AUDIO_BUFFER_MS as f64 / 1000.0 + 0.1);
        }
        self.wall.map_or(0.0, |w| w.elapsed().as_secs_f64())
    }
}

struct AudioShared {
    clock: Mutex<Clock>,
    paused: Mutex<bool>,
    cv: Condvar,
    stop: AtomicBool,
    ended: AtomicBool,
}

/// What one playback runs: ffmpeg, the sound thread, the frames read.
struct Playing {
    child: Child,
    video: Option<std::fs::File>,
    audio: Option<JoinHandle<Option<Box<dyn Sink>>>>,
    shared: Arc<AudioShared>,
    stderr: Arc<Mutex<String>>,
    /// Media seconds at output time 0 (the seek position).
    base: f64,
    speed: f64,
    fps: f64,
    frame_bytes: usize,
    /// Filled buffers waiting for their time: buffer, frame number.
    queue: VecDeque<(usize, u64)>,
    /// The buffer being read into, and how much of it is there.
    filling: Option<(usize, usize)>,
    next_frame: u64,
    video_done: bool,
    paused: bool,
    first_shown: bool,
    hardware: bool,
    started: Instant,
    src: Box<Source>,
}

struct Runner {
    rx: Receiver<Cmd>,
    status: Arc<Mutex<Status>>,
    wake: OwnedFd,
    opts: Options,
    target: FrameTarget,
    volume: Arc<AtomicU32>,
    play: Option<Playing>,
    speed: f64,
}

/// The picture size decoded: the video's, cut down to `max` (keeping the
/// shape, even sides for the chroma).
pub fn decode_size(w: u32, h: u32, max: (u32, u32)) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (0, 0);
    }
    let s = (max.0 as f64 / w as f64).min(max.1 as f64 / h as f64).min(1.0);
    let even = |v: f64| ((v.round() as u32) & !1).max(2);
    (even(w as f64 * s), even(h as f64 * s))
}

/// The frame rate shown: the video's, halved while above `cap`.
pub fn shown_fps(fps: f64, cap: f64) -> f64 {
    let mut f = if fps.is_finite() && fps > 1.0 { fps } else { 25.0 };
    while f > cap + 0.5 {
        f /= 2.0;
    }
    f
}

/// ffmpeg's arguments for a playback from `start` seconds.
pub fn ffmpeg_args(src: &Source, start: f64, size: (u32, u32), fps: f64, rate: u32, speed: f64, vaapi: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = ["-nostdin", "-hide_banner", "-loglevel", "error"].iter().map(|s| s.to_string()).collect();
    let input = |a: &mut Vec<String>, i: &Input, hw: bool| {
        if hw {
            if let Some(dev) = vaapi {
                a.extend(["-hwaccel".into(), "vaapi".into(), "-hwaccel_device".into(), dev.to_string()]);
            }
        }
        if i.remote() {
            a.extend(["-reconnect", "1", "-reconnect_streamed", "1", "-reconnect_on_network_error", "1", "-reconnect_delay_max", "5"].iter().map(|s| s.to_string()));
            if !i.headers.is_empty() {
                let h: String = i.headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
                a.extend(["-headers".into(), h]);
            }
        }
        if start > 0.0 {
            a.extend(["-ss".into(), format!("{start:.3}")]);
        }
        a.extend(["-i".into(), i.url.clone()]);
    };
    input(&mut a, &src.video, src.has_video);
    let audio_in = match &src.audio {
        Some(i) => {
            input(&mut a, i, false);
            1
        }
        None => 0,
    };
    if src.has_video {
        let mut vf = Vec::new();
        if (speed - 1.0).abs() > 1e-3 {
            vf.push(format!("setpts=PTS/{speed:.4}"));
        }
        vf.push(format!("scale={}:{}:flags=bilinear", size.0, size.1));
        vf.push("format=bgr0".into());
        a.extend(["-map".into(), "0:v:0".into(), "-an".into(), "-sn".into(), "-dn".into(), "-vf".into(), vf.join(",")]);
        a.extend(["-fps_mode".into(), "cfr".into(), "-r".into(), format!("{fps:.5}")]);
        a.extend(["-f".into(), "rawvideo".into(), "pipe:1".into()]);
    }
    if src.has_audio {
        a.extend(["-map".into(), format!("{audio_in}:a:0"), "-vn".into(), "-sn".into(), "-dn".into()]);
        if (speed - 1.0).abs() > 1e-3 {
            a.extend(["-af".into(), atempo(speed)]);
        }
        a.extend(["-ac".into(), "2".into(), "-ar".into(), rate.to_string(), "-f".into(), "s16le".into(), "pipe:3".into()]);
    }
    a
}

/// `atempo` takes 0.5 to 2 per stage: chain stages for the rest.
fn atempo(mut s: f64) -> String {
    let mut parts = Vec::new();
    while s > 2.0 {
        parts.push("atempo=2".to_string());
        s /= 2.0;
    }
    while s < 0.5 {
        parts.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    parts.push(format!("atempo={s:.4}"));
    parts.join(",")
}

/// What ffprobe says about a file or a URL (size, rate, length, streams).
pub fn probe(ffprobe: &str, input: &Input) -> Option<Source> {
    let mut cmd = Command::new(ffprobe);
    cmd.args(["-v", "error", "-show_entries", "stream=codec_type,width,height,avg_frame_rate,r_frame_rate:stream_disposition=attached_pic:format=duration", "-of", "json"]);
    if input.remote() && !input.headers.is_empty() {
        let h: String = input.headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
        cmd.args(["-headers", &h]);
    }
    cmd.arg("--").arg(&input.url);
    let out = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    Some(parse_probe(&v, input.clone()))
}

fn rate_of(s: &str) -> f64 {
    match s.split_once('/') {
        Some((a, b)) => {
            let (a, b) = (a.parse::<f64>().unwrap_or(0.0), b.parse::<f64>().unwrap_or(0.0));
            if b > 0.0 {
                a / b
            } else {
                0.0
            }
        }
        None => s.parse().unwrap_or(0.0),
    }
}

pub fn parse_probe(v: &serde_json::Value, input: Input) -> Source {
    let mut src = Source { video: input, ..Source::default() };
    src.duration = v.pointer("/format/duration").and_then(|d| d.as_str()).and_then(|d| d.parse().ok()).unwrap_or(0.0);
    for s in v["streams"].as_array().into_iter().flatten() {
        match s["codec_type"].as_str() {
            Some("video") if !src.has_video && s.pointer("/disposition/attached_pic").and_then(|a| a.as_i64()) != Some(1) => {
                src.has_video = true;
                src.width = s["width"].as_u64().unwrap_or(0) as u32;
                src.height = s["height"].as_u64().unwrap_or(0) as u32;
                let avg = rate_of(s["avg_frame_rate"].as_str().unwrap_or(""));
                let r = rate_of(s["r_frame_rate"].as_str().unwrap_or(""));
                src.fps = if avg > 1.0 && avg < 200.0 { avg } else { r };
            }
            Some("audio") => src.has_audio = true,
            _ => {}
        }
    }
    src
}

impl Runner {
    fn run(&mut self) {
        let mut idle = 0;
        loop {
            // Paused, a new playback still reads until its first frame shows.
            let busy = self.play.as_ref().is_some_and(|p| !p.paused || !p.first_shown);
            let cmd = if busy {
                idle = 0;
                match self.rx.try_recv() {
                    Ok(c) => Some(c),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            } else if idle >= IDLE_TURNS {
                // The compositor gave the last buffers back: nothing to read.
                match self.rx.recv() {
                    Ok(c) => Some(c),
                    Err(_) => return,
                }
            } else {
                idle += 1;
                match self.rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => {
                        self.target.pump(None);
                        None
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            if let Some(c) = cmd {
                idle = 0;
                match c {
                    Cmd::Quit => {
                        self.end_playback();
                        return;
                    }
                    Cmd::Open(src, start) => {
                        self.end_playback();
                        self.speed_reset();
                        self.start(src, start, None);
                    }
                    Cmd::Play => self.set_paused(false),
                    Cmd::Pause => self.set_paused(true),
                    Cmd::Seek(s) => self.restart_at(s),
                    Cmd::Speed(s) => {
                        let pos = self.position();
                        self.speed = s as f64;
                        if self.play.is_some() {
                            self.restart_at(pos);
                        }
                    }
                    Cmd::Stop => {
                        self.end_playback();
                        self.set_state(State::Idle, |s| s.position = 0.0);
                    }
                }
                continue;
            }
            if busy {
                self.step();
            }
        }
    }

    fn speed_reset(&mut self) {
        self.speed = 1.0;
    }

    fn wake(&self) {
        // SAFETY: one byte into our own non-blocking pipe; a full pipe
        // already wakes the window.
        unsafe {
            libc::write(self.wake.as_raw_fd(), [1u8].as_ptr().cast(), 1);
        }
    }

    fn set_state(&self, state: State, f: impl FnOnce(&mut Status)) {
        if let Ok(mut s) = self.status.lock() {
            let changed = s.state != state;
            s.state = state;
            f(&mut s);
            drop(s);
            if changed {
                self.wake();
            }
        }
    }

    fn position(&self) -> f64 {
        match &self.play {
            Some(p) => p.base + p.shared.clock.lock().map(|c| c.now()).unwrap_or(0.0) * p.speed,
            None => self.status.lock().map(|s| s.position).unwrap_or(0.0),
        }
    }

    fn restart_at(&mut self, pos: f64) {
        let Some(p) = self.play.take() else { return };
        let paused = p.paused;
        let src = p.src.clone();
        let hw = p.hardware;
        self.play = Some(p);
        self.end_playback();
        let dur = src.duration;
        let pos = if dur > 0.0 { pos.min((dur - 0.5).max(0.0)) } else { pos };
        self.start(src, pos, Some(hw));
        if paused {
            self.set_paused(true);
        }
    }

    fn set_paused(&mut self, on: bool) {
        let Some(p) = self.play.as_mut() else { return };
        if p.paused == on {
            return;
        }
        p.paused = on;
        if let Ok(mut c) = p.shared.clock.lock() {
            if on {
                let now = c.now();
                c.held = Some(now);
            } else if let Some(h) = c.held.take() {
                if c.heard.is_some() {
                    c.heard = Some((h, Instant::now()));
                } else {
                    c.wall = Some(Instant::now() - Duration::from_secs_f64(h.max(0.0)));
                }
            }
        }
        if let Ok(mut pz) = p.shared.paused.lock() {
            *pz = on;
            p.shared.cv.notify_all();
        }
        let pos = p.base + p.shared.clock.lock().map(|c| c.now()).unwrap_or(0.0) * p.speed;
        let ended = matches!(self.status.lock().map(|s| s.state), Ok(State::Ended));
        if !ended {
            self.set_state(if on { State::Paused } else if p_first_shown(&self.play) { State::Playing } else { State::Loading }, |s| s.position = pos);
        }
    }

    fn start(&mut self, src: Box<Source>, start: f64, hw: Option<bool>) {
        let small = self.opts.small;
        let (w, h) = decode_size(src.width, src.height, self.opts.max_size);
        let fps = shown_fps(src.fps, if small { MAX_FPS_SMALL } else { MAX_FPS });
        let has_video = src.has_video && w > 0;
        let mut src = src;
        src.has_video = has_video;
        if !has_video && !src.has_audio {
            self.set_state(State::Error, |s| s.error = "nothing to play".into());
            return;
        }
        self.set_state(State::Loading, |s| {
            s.position = start;
            s.duration = src.duration;
            s.size = (w, h);
            s.error.clear();
            s.shown = 0;
            s.dropped = 0;
        });
        let frame_bytes = w as usize * h as usize * 4;
        if has_video {
            let cap = if small { BUFFER_BYTES_SMALL } else { BUFFER_BYTES };
            let want = (fps * LOOKAHEAD_S).ceil() as usize + 3;
            let count = want.min(cap / frame_bytes.max(1)).max(4);
            if let Err(e) = self.target.set_format(w, h, count) {
                self.set_state(State::Error, |s| s.error = e);
                return;
            }
        }
        // The sink first: ffmpeg resamples to the rate it took.
        let mut sink_box = None;
        let mut rate = 48000;
        if src.has_audio {
            match sink::open(&self.opts.audio, 48000, AUDIO_BUFFER_MS) {
                Ok(s) => {
                    rate = s.format().rate;
                    sink_box = Some(s);
                }
                Err(e) => {
                    eprintln!("lite-videos: no sound ({e}), the picture plays alone");
                    src.has_audio = false;
                    if !has_video {
                        self.set_state(State::Error, |s| s.error = e);
                        return;
                    }
                }
            }
        }
        let hardware = hw.unwrap_or(self.opts.vaapi.is_some()) && has_video && self.opts.vaapi.is_some();
        let args = ffmpeg_args(&src, start, (w, h), fps, rate, self.speed, if hardware { self.opts.vaapi.as_deref() } else { None });
        let (ar, aw) = if src.has_audio { let (r, w) = pipe(); (Some(r), Some(w)) } else { (None, None) };
        if let Some(r) = &ar {
            set_nonblocking(r.as_raw_fd(), false);
        }
        if trace() {
            eprintln!("lite-videos: {} {}", self.opts.ffmpeg, args.join(" "));
        }
        let mut cmd = Command::new(&self.opts.ffmpeg);
        cmd.args(&args).stdin(Stdio::null()).stdout(if has_video { Stdio::piped() } else { Stdio::null() }).stderr(Stdio::piped());
        if let Some(w) = &aw {
            let fd = w.as_raw_fd();
            // SAFETY: in the child before exec: dup2 and fcntl only.
            unsafe {
                cmd.pre_exec(move || {
                    // dup2 onto itself keeps close-on-exec: clear it either way.
                    if fd != 3 && libc::dup2(fd, 3) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    libc::fcntl(3, libc::F_SETFD, 0);
                    let fl = libc::fcntl(3, libc::F_GETFL);
                    libc::fcntl(3, libc::F_SETFL, fl & !libc::O_NONBLOCK);
                    Ok(())
                });
            }
        }
        // Decoding at the lowest priority but the window's: the picture is
        // dropped before the interface lags.
        mark("ffmpeg starts");
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.set_state(State::Error, |s| s.error = format!("ffmpeg: {e}"));
                return;
            }
        };
        drop(aw);
        let stderr = Arc::new(Mutex::new(String::new()));
        if let Some(mut err) = child.stderr.take() {
            let keep = stderr.clone();
            let _ = std::thread::Builder::new().name("ffmpeg-log".into()).spawn(move || {
                let mut buf = [0u8; 2048];
                while let Ok(n) = err.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if let Ok(mut k) = keep.lock() {
                        k.push_str(&String::from_utf8_lossy(&buf[..n]));
                        let len = k.len();
                        if len > 4096 {
                            let cut = k.char_indices().map(|(i, _)| i).find(|&i| i >= len - 2048).unwrap_or(0);
                            k.drain(..cut);
                        }
                    }
                }
            });
        }
        let video = child.stdout.take().map(|o| {
            let fd = o.as_raw_fd();
            widen_pipe(fd);
            set_nonblocking(fd, true);
            // SAFETY: the ChildStdout's descriptor moves into the File.
            unsafe { std::fs::File::from_raw_fd(std::os::fd::IntoRawFd::into_raw_fd(o)) }
        });
        let shared = Arc::new(AudioShared { clock: Mutex::new(Clock::default()), paused: Mutex::new(false), cv: Condvar::new(), stop: AtomicBool::new(false), ended: AtomicBool::new(!src.has_audio) });
        if !src.has_audio {
            if let Ok(mut c) = shared.clock.lock() {
                // Started when the first frame comes.
                c.held = Some(0.0);
            }
        }
        let audio = match (ar, sink_box) {
            (Some(r), Some(s)) => {
                let sh = shared.clone();
                let vol = self.volume.clone();
                std::thread::Builder::new().name("video-sound".into()).spawn(move || sound(r, s, rate, sh, vol)).ok()
            }
            _ => None,
        };
        self.play = Some(Playing {
            child,
            video,
            audio,
            shared,
            stderr,
            base: start,
            speed: self.speed,
            fps,
            frame_bytes,
            queue: VecDeque::new(),
            filling: None,
            next_frame: 0,
            video_done: !has_video,
            paused: false,
            first_shown: !has_video,
            hardware,
            started: Instant::now(),
            src,
        });
        if !has_video {
            self.set_state(State::Playing, |_| {});
        }
    }

    fn end_playback(&mut self) {
        let Some(mut p) = self.play.take() else { return };
        p.shared.stop.store(true, Ordering::Release);
        if let Ok(mut pz) = p.shared.paused.lock() {
            *pz = false;
            p.shared.cv.notify_all();
        }
        let _ = p.child.kill();
        drop(p.video.take());
        if let Some(a) = p.audio.take() {
            let _ = a.join();
        }
        let _ = p.child.wait();
    }

    /// One turn while playing: read what came, show what is due, sleep until
    /// the next thing to do.
    fn step(&mut self) {
        self.target.pump(None);
        let Some(p) = self.play.as_mut() else { return };
        // Read frames while there is room.
        let mut eof = false;
        let mut failed = false;
        if !p.video_done {
            loop {
                if p.filling.is_none() {
                    let in_use: Vec<usize> = p.queue.iter().map(|q| q.0).collect();
                    let free = (0..self.target.count()).find(|&i| !self.target.busy(i) && !in_use.contains(&i));
                    match free {
                        Some(i) => p.filling = Some((i, 0)),
                        None => break,
                    }
                }
                let Some((i, got)) = p.filling else { break };
                let Some(file) = p.video.as_mut() else { break };
                let need = p.frame_bytes;
                let buf = &mut self.target.pixels(i)[..need];
                match file.read(&mut buf[got..]) {
                    Ok(0) => {
                        eof = true;
                        break;
                    }
                    Ok(n) => {
                        if got + n == need {
                            p.queue.push_back((i, p.next_frame));
                            p.next_frame += 1;
                            p.filling = None;
                        } else {
                            p.filling = Some((i, got + n));
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
            }
        }
        if eof || failed {
            p.video_done = true;
            p.filling = None;
        }
        // The first frame starts the clock (without sound) and the state.
        if !p.first_shown {
            if let Some(&(i, _)) = p.queue.front() {
                p.queue.pop_front();
                let shown = self.target.present(i);
                p.first_shown = true;
                mark("first frame shown");
                if let Ok(mut c) = p.shared.clock.lock() {
                    if p.audio.is_none() && !p.paused {
                        c.held = None;
                        c.wall = Some(Instant::now());
                    }
                }
                let hw = p.hardware;
                if let Ok(mut s) = self.status.lock() {
                    s.hardware = hw;
                    if shown {
                        s.shown += 1;
                    }
                }
                let paused = p.paused;
                let base = p.base;
                self.set_state(if paused { State::Paused } else { State::Playing }, |s| s.position = base);
                return;
            }
        }
        let p = self.play.as_mut().expect("playing");
        let now = p.shared.clock.lock().map(|c| c.now()).unwrap_or(0.0);
        let mut shown = 0u64;
        let mut dropped = 0u64;
        let mut wait = Duration::from_millis(20);
        while let Some(&(i, n)) = p.queue.front() {
            let due = n as f64 / p.fps;
            if now + 0.002 < due {
                wait = Duration::from_secs_f64((due - now).clamp(0.001, 0.05));
                break;
            }
            p.queue.pop_front();
            let late = now - due > LATE_S && p.queue.front().is_some_and(|&(_, m)| m as f64 / p.fps <= now);
            if late || !self.target.wanted() {
                dropped += 1;
                continue;
            }
            if self.target.present(i) {
                shown += 1;
            }
            wait = Duration::from_millis(1);
            break;
        }
        let pos = p.base + now * p.speed;
        let audio_done = p.shared.ended.load(Ordering::Acquire);
        let finished = p.video_done && p.queue.is_empty() && audio_done;
        let early_fail = finished && !p.first_shown || (p.video_done && !p.first_shown);
        let started = p.started;
        let hardware = p.hardware;
        if let Ok(mut s) = self.status.lock() {
            s.position = pos;
            s.shown += shown;
            s.dropped += dropped;
        }
        if early_fail {
            let status = p.child.try_wait().ok().flatten();
            if status.is_some() || finished {
                let msg = p.stderr.lock().map(|s| s.trim().lines().last().unwrap_or("").to_string()).unwrap_or_default();
                let src = p.src.clone();
                let base = p.base;
                self.end_playback();
                if hardware && started.elapsed() < Duration::from_secs(10) {
                    // The GPU would not decode this one: again on the processor.
                    eprintln!("lite-videos: hardware decoding failed ({msg}), decoding in software");
                    self.start(src, base, Some(false));
                } else {
                    self.set_state(State::Error, |s| s.error = if msg.is_empty() { "ffmpeg could not play this".into() } else { msg });
                }
                return;
            }
        }
        if finished {
            let dur = p.src.duration;
            self.end_playback();
            self.set_state(State::Ended, |s| s.position = if dur > 0.0 { dur } else { pos });
            return;
        }
        // Sleep on the picture pipe (when there is room to read) or until the
        // next frame is due.
        let p = self.play.as_ref().expect("playing");
        let room = !p.video_done && (p.filling.is_some() || p.queue.len() < self.target.count().saturating_sub(2));
        let ms = wait.as_millis().max(1) as i32;
        match (&p.video, room) {
            (Some(f), true) => {
                let mut fds = [libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
                // SAFETY: poll on our own descriptor.
                unsafe {
                    libc::poll(fds.as_mut_ptr(), 1, ms);
                }
            }
            _ => std::thread::sleep(Duration::from_millis(ms as u64)),
        }
    }
}

fn p_first_shown(p: &Option<Playing>) -> bool {
    p.as_ref().is_some_and(|p| p.first_shown)
}

/// The sound thread: PCM from ffmpeg to the sink, the volume applied, the
/// clock kept. Gives the sink back when done.
fn sound(r: OwnedFd, mut sink: Box<dyn Sink>, rate: u32, sh: Arc<AudioShared>, vol: Arc<AtomicU32>) -> Option<Box<dyn Sink>> {
    let mut file = std::fs::File::from(r);
    const CHUNK: usize = 2048;
    let mut bytes = vec![0u8; CHUNK * 4];
    let mut samples = vec![0i16; CHUNK * 2];
    let mut written: u64 = 0;
    let mut have = 0usize;
    loop {
        if sh.stop.load(Ordering::Acquire) {
            let _ = sink.flush();
            return Some(sink);
        }
        // Paused: the sink holds, and so does ffmpeg (its pipe fills).
        {
            let mut pz = sh.paused.lock().ok()?;
            if *pz {
                let _ = sink.pause(true);
                while *pz && !sh.stop.load(Ordering::Acquire) {
                    pz = sh.cv.wait(pz).ok()?;
                }
                drop(pz);
                if sh.stop.load(Ordering::Acquire) {
                    continue;
                }
                if let Ok(false) = sink.pause(false) {
                    // The sink dropped what it held: the clock goes on from
                    // what was heard.
                    written = written.saturating_sub(sink.delay());
                }
            }
        }
        match file.read(&mut bytes[have..]) {
            Ok(0) | Err(_) => {
                let _ = sink.drain();
                sh.ended.store(true, Ordering::Release);
                if let Ok(mut c) = sh.clock.lock() {
                    // The sound is over: the picture goes on by the wall clock.
                    let t = written as f64 / rate as f64;
                    c.heard = None;
                    if c.held.is_none() {
                        c.wall = Some(Instant::now() - Duration::from_secs_f64(t));
                    }
                }
                return Some(sink);
            }
            Ok(n) => {
                have += n;
                let frames = have / 4;
                if frames == 0 {
                    continue;
                }
                let v = f32::from_bits(vol.load(Ordering::Relaxed));
                let gain = (v * v * 65536.0) as i32;
                for (k, s) in samples[..frames * 2].iter_mut().enumerate() {
                    let raw = i16::from_le_bytes([bytes[k * 2], bytes[k * 2 + 1]]) as i32;
                    *s = ((raw * gain) >> 16) as i16;
                }
                let used = frames * 4;
                bytes.copy_within(used..have, 0);
                have -= used;
                if sink.write(&samples[..frames * 2]).is_err() {
                    sh.ended.store(true, Ordering::Release);
                    return Some(sink);
                }
                written += frames as u64;
                let heard = written.saturating_sub(sink.delay()) as f64 / rate as f64;
                if let Ok(mut c) = sh.clock.lock() {
                    if c.held.is_none() {
                        c.heard = Some((heard, Instant::now()));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_size_keeps_shape_and_even_sides() {
        assert_eq!(decode_size(854, 480, (1280, 720)), (854, 480));
        assert_eq!(decode_size(3840, 2160, (1920, 1080)), (1920, 1080));
        assert_eq!(decode_size(1921, 1081, (1280, 720)), (1278, 720));
        assert_eq!(decode_size(0, 480, (1280, 720)), (0, 0));
        let (w, h) = decode_size(1000, 1000, (640, 480));
        assert_eq!((w, h), (480, 480));
    }

    #[test]
    fn fps_is_halved_above_the_cap() {
        assert_eq!(shown_fps(60.0, 30.0), 30.0);
        assert_eq!(shown_fps(29.97, 30.0), 29.97);
        assert_eq!(shown_fps(0.0, 30.0), 25.0);
        assert_eq!(shown_fps(120.0, 60.0), 60.0);
    }

    #[test]
    fn ffmpeg_args_map_both_pipes() {
        let src = Source { video: Input::new("/v/a.mkv"), width: 854, height: 480, fps: 30.0, has_audio: true, has_video: true, ..Source::default() };
        let a = ffmpeg_args(&src, 12.5, (854, 480), 30.0, 44100, 1.0, None);
        let s = a.join(" ");
        assert!(s.contains("-ss 12.500 -i /v/a.mkv"), "{s}");
        assert!(s.contains("-map 0:v:0 -an -sn -dn -vf scale=854:480:flags=bilinear,format=bgr0 -fps_mode cfr -r 30.00000 -f rawvideo pipe:1"), "{s}");
        assert!(s.contains("-map 0:a:0 -vn -sn -dn -ac 2 -ar 44100 -f s16le pipe:3"), "{s}");
        assert!(!s.contains("hwaccel"));
    }

    #[test]
    fn ffmpeg_args_for_two_inputs_with_headers_and_speed() {
        let mut v = Input::new("https://v.example/v");
        v.headers.push(("User-Agent".into(), "x".into()));
        let src = Source { video: v, audio: Some(Input::new("https://v.example/a")), width: 640, height: 360, fps: 25.0, has_audio: true, has_video: true, ..Source::default() };
        let a = ffmpeg_args(&src, 0.0, (640, 360), 25.0, 48000, 1.5, Some("/dev/dri/renderD128"));
        let s = a.join(" ");
        assert!(s.starts_with("-nostdin -hide_banner -loglevel error -hwaccel vaapi -hwaccel_device /dev/dri/renderD128 -reconnect 1"), "{s}");
        assert!(s.contains("-headers User-Agent: x\r\n -i https://v.example/v"));
        assert!(s.contains("-i https://v.example/a"));
        assert!(!s.contains("-ss"));
        assert!(s.contains("-vf setpts=PTS/1.5000,scale="));
        assert!(s.contains("-map 1:a:0"));
        assert!(s.contains("-af atempo=1.5000"));
    }

    #[test]
    fn atempo_chains_outside_its_range() {
        assert_eq!(atempo(3.0), "atempo=2,atempo=1.5000");
        assert_eq!(atempo(0.25), "atempo=0.5,atempo=0.5000");
    }

    #[test]
    fn probe_json_is_read() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"streams":[{"codec_type":"video","width":854,"height":480,"avg_frame_rate":"30000/1001","r_frame_rate":"30000/1001"},{"codec_type":"audio"},{"codec_type":"video","width":300,"height":300,"disposition":{"attached_pic":1}}],"format":{"duration":"10.0"}}"#,
        )
        .unwrap();
        let s = parse_probe(&v, Input::new("x"));
        assert!(s.has_video && s.has_audio);
        assert_eq!((s.width, s.height), (854, 480));
        assert!((s.fps - 29.97).abs() < 0.01);
        assert_eq!(s.duration, 10.0);
    }
}
