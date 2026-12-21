//! The playback engine: one thread decodes and writes to the sink, a short
//! thread opens each file or stream so a slow server never holds the
//! controls.
//!
//! - **Gapless.** The owner names the next item ([`Engine::set_next`]); it is
//!   opened 15 s before the current one ends and its first frames follow
//!   the last ones of the current item in the same sink, without a drain,
//!   when both have the same rate. The item heard changes (the `Started`
//!   event) when the sink actually reaches it.
//! - **Position.** What is heard is the frames written minus the sink's
//!   delay, so the position never runs ahead of the sound.
//! - **Pause.** The sink pauses (a card's hardware pause keeps its buffer);
//!   after 30 s of pause the device is let go, and resuming opens it again
//!   at the position heard.
//! - **Volume** is applied while converting, so a change is heard after the
//!   sink's buffer (about half a second).
//! - **Events** wake the owner through a pipe ([`Engine::fd`]) that a
//!   `poll` loop can wait on; nothing is sent while nothing changes.

use std::collections::VecDeque;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::decode::{self, Decoder};
use crate::resample::Resampler;
use crate::sink::{self, Sink, Spec};
use crate::stream::{Handle, HttpSource};

/// About this much audio waits in the sink: few wake-ups, half a second of
/// lag for the volume.
pub const BUFFER_MS: u32 = 500;
/// Frames converted before each write to the sink.
const CHUNK: usize = 4096;
/// Open the next item this long before the current one ends.
const PRELOAD_S: f64 = 15.0;
/// Let the device go after this long paused.
const RELEASE_AFTER: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Media {
    File(PathBuf),
    Url(String),
}

/// Something to play. `key` is the owner's name for it, given back in the
/// events and the status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub key: String,
    pub media: Media,
}

impl Item {
    pub fn file(key: impl Into<String>, path: impl Into<PathBuf>) -> Item {
        Item { key: key.into(), media: Media::File(path.into()) }
    }

    pub fn url(key: impl Into<String>, url: impl Into<String>) -> Item {
        Item { key: key.into(), media: Media::Url(url.into()) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Idle,
    /// Opening, or waiting for a stream's first bytes.
    Loading,
    Playing,
    Paused,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub key: Option<String>,
    pub state: State,
    /// Seconds heard in the current item.
    pub position: f64,
    pub duration: Option<f64>,
    /// A stream with no end (a station).
    pub live: bool,
    /// A station's in-stream title.
    pub title: Option<String>,
    /// A station's name (`icy-name`).
    pub station: Option<String>,
    pub codec: &'static str,
    pub rate: u32,
    pub sink: String,
    pub volume: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// `key` is heard from now on (also after a gapless change).
    Started { key: String, duration: Option<f64> },
    /// The last item ended and nothing follows.
    Ended { key: String },
    /// The item could not be played.
    Error { key: String, message: String },
    /// A station's in-stream title changed.
    Title { key: String, title: String },
    /// Pause, resume, a seek: the position or the state changed.
    Changed,
}

enum Cmd {
    Play(Item, f64, bool),
    Next(Option<Item>),
    Pause,
    Resume,
    Stop,
    Seek(f64),
    Volume(f32),
    Opened(u64, Result<Box<Opened>, (String, String)>),
    Quit,
}

struct Opened {
    item: Item,
    dec: Decoder,
    http: Option<Handle>,
    live: bool,
    station: Option<String>,
}

pub struct Engine {
    tx: Sender<Cmd>,
    events: Receiver<Event>,
    wake: OwnedFd,
    status: Arc<Mutex<Status>>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
    }
}

impl Engine {
    /// Starts the engine thread; the sink opens with the first item.
    pub fn start(spec: Spec) -> Engine {
        let (tx, rx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let mut fds = [0i32; 2];
        // SAFETY: pipe2 fills the two descriptors.
        unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) };
        // SAFETY: both descriptors were just created and are owned here.
        let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        let status = Arc::new(Mutex::new(Status { volume: 1.0, ..Status::default() }));
        let mut worker = Worker {
            spec,
            rx,
            tx: tx.clone(),
            events: etx,
            wake: w,
            status: status.clone(),
            sink: None,
            out_rate: 0,
            res: None,
            cur: None,
            next: None,
            pre: None,
            opening: None,
            opening_next: None,
            gen: 0,
            vol: 1.0,
            paused: false,
            paused_at: None,
            released_at: None,
            pcm: Vec::with_capacity(CHUNK * 4),
            tmp: Vec::with_capacity(CHUNK * 4),
            written: 0,
            segments: VecDeque::new(),
            decoded: 0.0,
            title_seq: 0,
            waiting_next: false,
        };
        let _ = std::thread::Builder::new().name("lite-audio".into()).spawn(move || worker.run());
        Engine { tx, events: erx, wake: r, status }
    }

    /// Plays `item` from `at` seconds (paused when `paused`), dropping what played.
    pub fn play(&self, item: Item, at: f64, paused: bool) {
        let _ = self.tx.send(Cmd::Play(item, at, paused));
    }

    /// What follows the current item (none: stop at its end).
    pub fn set_next(&self, item: Option<Item>) {
        let _ = self.tx.send(Cmd::Next(item));
    }

    pub fn pause(&self) {
        let _ = self.tx.send(Cmd::Pause);
    }

    pub fn resume(&self) {
        let _ = self.tx.send(Cmd::Resume);
    }

    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Stop);
    }

    pub fn seek(&self, secs: f64) {
        let _ = self.tx.send(Cmd::Seek(secs));
    }

    /// 0.0 to 1.0.
    pub fn set_volume(&self, v: f32) {
        let _ = self.tx.send(Cmd::Volume(v.clamp(0.0, 1.0)));
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Readable when events wait.
    pub fn fd(&self) -> BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.wake.as_fd()
    }

    /// The events since the last call.
    pub fn events(&self) -> Vec<Event> {
        let mut buf = [0u8; 64];
        // SAFETY: reading our own non-blocking pipe into a local buffer.
        while unsafe { libc::read(self.wake.as_raw_fd(), buf.as_mut_ptr() as *mut _, buf.len()) } > 0 {}
        self.events.try_iter().collect()
    }
}

struct Playing {
    item: Item,
    dec: Decoder,
    http: Option<Handle>,
    live: bool,
}

/// From which written frame an item is heard.
struct Segment {
    start: u64,
    key: String,
    /// Its position at `start`, in seconds.
    base: f64,
    duration: Option<f64>,
    live: bool,
}

struct Worker {
    spec: Spec,
    rx: Receiver<Cmd>,
    tx: Sender<Cmd>,
    events: Sender<Event>,
    wake: OwnedFd,
    status: Arc<Mutex<Status>>,
    sink: Option<Box<dyn Sink>>,
    out_rate: u32,
    res: Option<Resampler>,
    cur: Option<Playing>,
    next: Option<Item>,
    pre: Option<Box<Opened>>,
    /// The play request being opened: generation, start, paused.
    opening: Option<(u64, f64, bool)>,
    /// The generation of the next item being opened.
    opening_next: Option<u64>,
    gen: u64,
    vol: f32,
    paused: bool,
    paused_at: Option<Instant>,
    /// The device was let go during a long pause at this position.
    released_at: Option<f64>,
    /// Converted frames (at the sink's rate) not written yet.
    pcm: Vec<i16>,
    tmp: Vec<i16>,
    /// Frames written to the sink since it was last emptied.
    written: u64,
    segments: VecDeque<Segment>,
    /// Seconds decoded in the current item.
    decoded: f64,
    title_seq: u64,
    /// The current item ended; the next one is still opening.
    waiting_next: bool,
}

impl Worker {
    fn emit(&self, e: Event) {
        let _ = self.events.send(e);
        // SAFETY: one byte into our own non-blocking pipe.
        unsafe { libc::write(self.wake.as_raw_fd(), b"!".as_ptr() as *const _, 1) };
    }

    fn active(&self) -> bool {
        self.cur.is_some() && !self.paused && !self.waiting_next
    }

    fn run(&mut self) {
        loop {
            let cmd = if self.active() {
                match self.rx.try_recv() {
                    Ok(c) => Some(c),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            } else {
                let wait = if self.paused && self.sink.is_some() { RELEASE_AFTER } else { Duration::from_secs(3600) };
                match self.rx.recv_timeout(wait) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => {
                        self.maybe_release();
                        None
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            if let Some(c) = cmd {
                if !self.command(c) {
                    return;
                }
                continue;
            }
            if self.active() {
                self.step();
            }
        }
    }

    fn command(&mut self, c: Cmd) -> bool {
        match c {
            Cmd::Quit => {
                self.stop_all();
                return false;
            }
            Cmd::Play(item, at, paused) => {
                self.stop_all();
                self.gen += 1;
                self.opening = Some((self.gen, at, paused));
                self.paused = paused;
                self.set_status(|s| {
                    s.key = Some(item.key.clone());
                    s.state = State::Loading;
                    s.position = at;
                    s.duration = None;
                    s.title = None;
                    s.station = None;
                });
                self.emit(Event::Changed);
                self.open_async(item, self.gen);
            }
            Cmd::Next(item) => {
                if self.next != item {
                    self.pre = None;
                    self.opening_next = None;
                    self.next = item;
                }
                if self.waiting_next {
                    self.end_of_item();
                }
            }
            Cmd::Pause => {
                if self.cur.is_some() && !self.paused {
                    self.paused = true;
                    self.paused_at = Some(Instant::now());
                    self.flush_pcm_on_pause();
                    self.set_status(|s| s.state = State::Paused);
                    self.emit(Event::Changed);
                } else if self.opening.is_some() {
                    self.paused = true;
                    if let Some(o) = &mut self.opening {
                        o.2 = true;
                    }
                }
            }
            Cmd::Resume => {
                if self.opening.is_some() {
                    self.paused = false;
                    if let Some(o) = &mut self.opening {
                        o.2 = false;
                    }
                } else if self.cur.is_some() && self.paused {
                    self.paused = false;
                    self.paused_at = None;
                    if let Some(at) = self.released_at.take() {
                        self.restart_at(at);
                    } else if let Some(s) = &mut self.sink {
                        if !s.pause(false).unwrap_or(false) {
                            // The sink dropped its buffer: go back to what was heard.
                            let at = self.position();
                            self.restart_at(at);
                        }
                    }
                    self.set_status(|s| s.state = State::Playing);
                    self.emit(Event::Changed);
                }
            }
            Cmd::Stop => {
                let key = self.cur.as_ref().map(|c| c.item.key.clone());
                self.stop_all();
                self.set_status(|s| {
                    s.state = State::Idle;
                    s.key = None;
                    s.position = 0.0;
                });
                if key.is_some() {
                    self.emit(Event::Changed);
                }
            }
            Cmd::Seek(secs) => {
                if self.cur.as_ref().is_some_and(|c| !c.live) {
                    self.restart_at(secs);
                    self.emit(Event::Changed);
                } else if let Some(o) = &mut self.opening {
                    o.1 = secs;
                }
            }
            Cmd::Volume(v) => {
                self.vol = v;
                self.set_status(|s| s.volume = v);
            }
            Cmd::Opened(gen, res) => self.opened(gen, res),
        }
        true
    }

    fn open_async(&self, item: Item, gen: u64) {
        let tx = self.tx.clone();
        let _ = std::thread::Builder::new().name("lite-audio-open".into()).spawn(move || {
            let key = item.key.clone();
            let res = open_item(item).map(Box::new).map_err(|e| (key, e));
            let _ = tx.send(Cmd::Opened(gen, res));
        });
    }

    fn opened(&mut self, gen: u64, res: Result<Box<Opened>, (String, String)>) {
        if self.opening_next == Some(gen) {
            self.opening_next = None;
            match res {
                Ok(o) if self.next.as_ref() == Some(&o.item) => {
                    self.pre = Some(o);
                    if self.waiting_next {
                        self.end_of_item();
                    }
                }
                Ok(_) => {}
                Err((key, message)) => {
                    // Not playable: the owner moves on.
                    self.next = None;
                    self.emit(Event::Error { key, message });
                    if self.waiting_next {
                        self.end_of_item();
                    }
                }
            }
            return;
        }
        let Some((g, at, paused)) = self.opening else { return };
        if g != gen {
            return;
        }
        self.opening = None;
        match res {
            Err((key, message)) => {
                self.set_status(|s| {
                    s.state = State::Idle;
                    s.key = None;
                });
                self.emit(Event::Error { key, message });
            }
            Ok(o) => {
                let mut base = 0.0;
                let Opened { item, mut dec, http, live, station } = *o;
                if at > 0.0 && !live {
                    base = dec.seek(at).unwrap_or(0.0);
                }
                let duration = dec.duration;
                let key = item.key.clone();
                self.decoded = base;
                self.written = 0;
                self.segments.clear();
                self.segments.push_back(Segment { start: 0, key: key.clone(), base, duration, live });
                let codec = dec.codec;
                let rate = dec.rate;
                self.cur = Some(Playing { item, dec, http, live });
                self.paused = paused;
                if paused {
                    self.paused_at = Some(Instant::now());
                    // Nothing heard yet: opening the device waits for resume.
                    self.released_at = Some(base);
                }
                self.set_status(|s| {
                    s.key = Some(key.clone());
                    s.state = if paused { State::Paused } else { State::Playing };
                    s.position = base;
                    s.duration = duration;
                    s.live = live;
                    s.codec = codec;
                    s.rate = rate;
                    s.station = station;
                    s.title = None;
                });
                self.emit(Event::Started { key, duration });
            }
        }
    }

    /// Decodes one packet; writes when a chunk is full.
    fn step(&mut self) {
        let Some(cur) = &mut self.cur else { return };
        self.tmp.clear();
        let res = cur.dec.next(&mut self.tmp, self.vol * self.vol);
        let src_rate = cur.dec.rate;
        match res {
            Ok(true) => {
                self.decoded += (self.tmp.len() / 2) as f64 / src_rate.max(1) as f64;
                if !self.ensure_sink(src_rate) {
                    return;
                }
                if let Some(r) = &mut self.res {
                    r.process(&self.tmp, &mut self.pcm);
                } else {
                    self.pcm.extend_from_slice(&self.tmp);
                }
                if self.pcm.len() >= CHUNK * 2 {
                    self.write_pcm();
                }
                self.maybe_preload();
            }
            Ok(false) => self.end_of_item(),
            Err(e) => {
                let key = cur.item.key.clone();
                self.emit(Event::Error { key, message: e });
                self.end_of_item();
            }
        }
    }

    /// Opens the sink for `rate` (or keeps it), with a resampler when the
    /// card plays another rate.
    fn ensure_sink(&mut self, rate: u32) -> bool {
        if self.sink.is_some() {
            if self.res.as_ref().map(|r| r.rates().0).unwrap_or(self.out_rate) == rate {
                return true;
            }
            // The rate changed inside a stream: play what is there, then reopen.
            self.write_pcm();
            if let Some(s) = &mut self.sink {
                let _ = s.drain();
            }
            self.rebase();
            self.sink = None;
        }
        match sink::open(&self.spec, rate, BUFFER_MS) {
            Ok(s) => {
                self.out_rate = s.format().rate;
                self.res = (self.out_rate != rate).then(|| Resampler::new(rate, self.out_rate));
                let name = s.name();
                self.set_status(|st| st.sink = name);
                self.sink = Some(s);
                true
            }
            Err(e) => {
                let key = self.cur.as_ref().map(|c| c.item.key.clone()).unwrap_or_default();
                self.stop_all();
                self.set_status(|s| s.state = State::Idle);
                self.emit(Event::Error { key, message: e });
                false
            }
        }
    }

    fn write_pcm(&mut self) {
        if self.pcm.is_empty() {
            return;
        }
        let Some(s) = &mut self.sink else {
            self.pcm.clear();
            return;
        };
        if let Err(e) = s.write(&self.pcm) {
            let key = self.cur.as_ref().map(|c| c.item.key.clone()).unwrap_or_default();
            self.pcm.clear();
            self.sink = None;
            self.stop_all();
            self.set_status(|s| s.state = State::Idle);
            self.emit(Event::Error { key, message: format!("sound output: {e}") });
            return;
        }
        self.written += (self.pcm.len() / 2) as u64;
        self.pcm.clear();
        self.update_position();
    }

    /// The frames heard so far (written minus what waits in the sink).
    fn heard(&mut self) -> u64 {
        let d = self.sink.as_mut().map(|s| s.delay()).unwrap_or(0);
        self.written.saturating_sub(d)
    }

    fn position(&mut self) -> f64 {
        let heard = self.heard();
        let rate = self.out_rate.max(1) as f64;
        match self.segments.iter().rev().find(|s| s.start <= heard) {
            Some(s) => s.base + (heard - s.start) as f64 / rate,
            None => 0.0,
        }
    }

    /// After a write: the position, a gapless change reached, a new title.
    fn update_position(&mut self) {
        let heard = self.heard();
        while self.segments.len() > 1 && self.segments[1].start <= heard {
            self.segments.pop_front();
            let s = &self.segments[0];
            let (key, duration, live) = (s.key.clone(), s.duration, s.live);
            self.set_status(|st| {
                st.key = Some(key.clone());
                st.duration = duration;
                st.live = live;
                st.title = None;
            });
            self.emit(Event::Started { key, duration });
        }
        let pos = self.position();
        self.set_status(|s| s.position = pos);
        let title = self.cur.as_ref().and_then(|c| c.http.as_ref()).map(|h| h.title());
        if let Some((seq, Some(t))) = title {
            if seq != self.title_seq {
                self.title_seq = seq;
                let key = self.cur.as_ref().map(|c| c.item.key.clone()).unwrap_or_default();
                self.set_status(|s| s.title = Some(t.clone()));
                self.emit(Event::Title { key, title: t });
            }
        }
    }

    fn maybe_preload(&mut self) {
        let Some(cur) = &self.cur else { return };
        if self.pre.is_some() || self.opening_next.is_some() || cur.live {
            return;
        }
        let Some(next) = self.next.clone() else { return };
        let near_end = cur.dec.duration.is_some_and(|d| d - self.decoded < PRELOAD_S);
        if near_end {
            self.gen += 1;
            self.opening_next = Some(self.gen);
            self.open_async(next, self.gen);
        }
    }

    /// The current item has no more frames.
    fn end_of_item(&mut self) {
        let ended = self.cur.as_ref().map(|c| c.item.key.clone()).unwrap_or_default();
        if self.next.is_some() && self.pre.is_none() {
            if self.opening_next.is_none() {
                let next = self.next.clone().unwrap();
                self.gen += 1;
                self.opening_next = Some(self.gen);
                self.open_async(next, self.gen);
            }
            self.write_pcm();
            self.waiting_next = true;
            return;
        }
        self.waiting_next = false;
        match self.pre.take() {
            Some(o) => {
                let Opened { item, dec, http, live, station } = *o;
                self.next = None;
                let same_rate = self.res.as_ref().map(|r| r.rates().0).unwrap_or(self.out_rate) == dec.rate && self.sink.is_some();
                if !same_rate {
                    self.write_pcm();
                    if let Some(s) = &mut self.sink {
                        let _ = s.drain();
                    }
                    self.sink = None;
                    self.res = None;
                    self.written = 0;
                    self.segments.clear();
                }
                let start = self.written + (self.pcm.len() / 2) as u64;
                let key = item.key.clone();
                let duration = dec.duration;
                self.segments.push_back(Segment { start, key: key.clone(), base: 0.0, duration, live });
                self.decoded = 0.0;
                self.title_seq = 0;
                let (codec, rate) = (dec.codec, dec.rate);
                self.cur = Some(Playing { item, dec, http, live });
                self.set_status(|s| {
                    s.codec = codec;
                    s.rate = rate;
                    s.station = station;
                });
                if !same_rate {
                    // Nothing else plays: it is heard now.
                    self.segments.pop_front();
                    self.set_status(|s| {
                        s.key = Some(key.clone());
                        s.duration = duration;
                        s.live = live;
                        s.position = 0.0;
                    });
                    self.emit(Event::Started { key, duration });
                }
            }
            None => {
                self.write_pcm();
                if let Some(s) = &mut self.sink {
                    let _ = s.drain();
                }
                self.update_position();
                // Let the device go: another program may want it.
                self.sink = None;
                self.res = None;
                self.cur = None;
                self.written = 0;
                self.segments.clear();
                self.set_status(|s| {
                    s.state = State::Idle;
                    s.key = None;
                    s.position = 0.0;
                });
                self.emit(Event::Ended { key: ended });
            }
        }
    }

    /// Plays the current item again from `at` (a seek, a resume after the
    /// sink lost its buffer).
    fn restart_at(&mut self, at: f64) {
        let Some(cur) = &mut self.cur else { return };
        let landed = if cur.live { 0.0 } else { cur.dec.seek(at).unwrap_or(at) };
        let (key, duration, live) = (cur.item.key.clone(), cur.dec.duration, cur.live);
        self.pcm.clear();
        if let Some(s) = &mut self.sink {
            let _ = s.flush();
        }
        if let Some(r) = &mut self.res {
            r.reset();
        }
        self.written = 0;
        self.decoded = landed;
        self.segments.clear();
        self.segments.push_back(Segment { start: 0, key, base: landed, duration, live });
        // A preloaded next item is still right.
        self.set_status(|s| s.position = landed);
    }

    /// Paused: what is not written yet stays for later.
    fn flush_pcm_on_pause(&mut self) {
        if let Some(s) = &mut self.sink {
            if !s.pause(true).unwrap_or(false) {
                // Dropped: resume starts again from what was heard.
                let at = self.position();
                self.released_at = Some(at);
                self.sink = None;
            }
        }
        let pos = self.position();
        self.set_status(|s| s.position = pos);
    }

    fn maybe_release(&mut self) {
        if self.paused && self.sink.is_some() && self.paused_at.is_some_and(|t| t.elapsed() >= RELEASE_AFTER) {
            let at = self.position();
            self.released_at = Some(at);
            self.sink = None;
            self.res = None;
        }
    }

    /// Rebases the segments after the sink was emptied by a drain.
    fn rebase(&mut self) {
        let pos = self.position();
        if let Some(s) = self.segments.back_mut() {
            s.start = 0;
            s.base = pos;
        }
        while self.segments.len() > 1 {
            self.segments.pop_front();
        }
        self.written = 0;
    }

    fn stop_all(&mut self) {
        if let Some(c) = &self.cur {
            if let Some(h) = &c.http {
                h.stop();
            }
        }
        if let Some(p) = &self.pre {
            if let Some(h) = &p.http {
                h.stop();
            }
        }
        if let Some(s) = &mut self.sink {
            let _ = s.flush();
        }
        self.sink = None;
        self.res = None;
        self.cur = None;
        self.pre = None;
        self.opening = None;
        self.opening_next = None;
        self.waiting_next = false;
        self.paused = false;
        self.paused_at = None;
        self.released_at = None;
        self.pcm.clear();
        self.written = 0;
        self.segments.clear();
    }

    fn set_status(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status.lock().unwrap());
    }
}

/// Opens a file or a stream and its decoder (on the opener thread).
fn open_item(item: Item) -> Result<Opened, String> {
    match &item.media {
        Media::File(p) => {
            let dec = Decoder::open_file(p)?;
            Ok(Opened { item, dec, http: None, live: false, station: None })
        }
        Media::Url(u) => {
            let src = HttpSource::open(u).map_err(|e| e.to_string())?;
            let handle = src.handle();
            let info = src.info.clone();
            let ext = decode::ext_for_mime(&info.content_type).or_else(|| {
                let path = u.split(['?', '#']).next().unwrap_or("");
                let e = path.rsplit('.').next()?;
                ["mp3", "aac", "m4a", "ogg", "oga", "opus", "flac", "wav"].into_iter().find(|x| x.eq_ignore_ascii_case(e))
            });
            let mut dec = Decoder::open(Box::new(src), ext).inspect_err(|_| handle.stop())?;
            // A stream with no length is a station, whatever its frames say.
            let live = info.live;
            if live {
                dec.duration = None;
            }
            Ok(Opened { item, dec, http: Some(handle), live, station: info.name })
        }
    }
}
