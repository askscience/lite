//! Plays the preview the core renders ([`preview`]).
//!
//! The pieces are the export's own picture, so the player only shows them. A
//! run of finished pieces goes into one ffmpeg, which decodes them as one
//! stream and scales to the stage's own pixels; the sound's pieces go to the
//! sound card, whose clock the pictures follow (the wall clock without sound).
//! At a piece that is not finished the player waits for it.
//!
//! A still picture (the playhead moved, the project changed) is one exact
//! frame of the same graph. Threads sleep on conditions: an editor nobody
//! touches costs nothing.

use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lite_audio::sink::{self, Sink, Spec};
use lite_capture_core::editor::preview::{self, Pending, PieceState, Plan, Ready};
use lite_capture_core::editor::project::Project;
use lite_ui::tiny_skia::{IntSize, Pixmap};

use crate::wake::Waker;

/// Rendered in advance of the playhead, seconds.
const AHEAD: f64 = 30.0;
const RATE: u32 = 48_000;
/// About this much sound waits in the sink.
const BUFFER_MS: u32 = 200;
/// Sound handed over at once, in frames.
const CHUNK: usize = 2048;
/// The header of a sound piece.
const WAV_HEAD: usize = 44;
/// However late, a picture shows this often.
const LATEST: Duration = Duration::from_millis(250);
/// Plans follow each other at least this far apart.
const PLAN_EVERY: Duration = Duration::from_millis(120);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the window asks of the helpers.
#[derive(Default)]
struct Want {
    project: Option<Arc<Project>>,
    /// Counts the project's changes.
    epoch: u64,
    t: f64,
    /// The stage, in device pixels.
    stage: (u32, u32),
    /// A plan is due.
    plan: bool,
    /// A still picture is due.
    still: bool,
    quit: bool,
}

struct Shared {
    want: Mutex<Want>,
    asked: Condvar,
    plan: Mutex<Option<(u64, Arc<Plan>)>>,
    planned: Condvar,
    /// The newest picture nobody took yet.
    frame: Mutex<Option<Pixmap>>,
    /// Buffers to use again.
    spare: Mutex<Vec<Vec<u8>>>,
    error: Mutex<Option<String>>,
    waker: Waker,
}

impl Shared {
    fn ask(&self, f: impl FnOnce(&mut Want)) {
        f(&mut lock(&self.want));
        self.asked.notify_all();
    }

    fn put(&self, p: Pixmap) {
        let old = lock(&self.frame).replace(p);
        if let Some(o) = old {
            self.recycle(o);
        }
        self.waker.wake();
    }

    fn recycle(&self, p: Pixmap) {
        let mut s = lock(&self.spare);
        if s.len() < 3 {
            s.push(p.take());
        }
    }

    fn buffer(&self, len: usize) -> Vec<u8> {
        let mut b = lock(&self.spare).pop().unwrap_or_default();
        b.resize(len, 0);
        b
    }

    fn fail(&self, e: String) {
        *lock(&self.error) = Some(e);
        self.waker.wake();
    }

    fn latest(&self, epoch: u64) -> Option<Arc<Plan>> {
        lock(&self.plan).as_ref().filter(|(e, _)| *e == epoch).map(|(_, p)| p.clone())
    }
}

/// How a playback goes on.
#[derive(Clone, Copy, Debug, Default)]
struct Going {
    t: f64,
    waiting: bool,
    ended: bool,
}

/// A running playback.
struct Run {
    stop: AtomicBool,
    child: Mutex<Option<Child>>,
    going: Mutex<Going>,
    bell: Condvar,
}

impl Run {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn end(&self) {
        self.stop.store(true, Ordering::Release);
        self.kill();
        self.bell.notify_all();
    }

    fn kill(&self) {
        if let Some(c) = lock(&self.child).as_mut() {
            let _ = c.kill();
        }
    }

    /// Sleeps, or less when the playback ends.
    fn rest(&self, d: Duration) {
        let g = lock(&self.going);
        if !self.stopped() {
            let _ = self.bell.wait_timeout(g, d);
        }
    }
}

/// The time of the timeline that is heard now.
#[derive(Default)]
struct Clock {
    heard: Option<(f64, Instant)>,
    /// Without sound: when timeline second 0 was.
    wall: Option<Instant>,
}

impl Clock {
    fn now(&self) -> Option<f64> {
        match self.heard {
            // Between two readings the sound goes on at its pace.
            Some((t, at)) => Some(t + at.elapsed().as_secs_f64().min(BUFFER_MS as f64 / 1000.0 + 0.1)),
            None => self.wall.map(|w| w.elapsed().as_secs_f64()),
        }
    }

    fn by_the_wall(&mut self, t: f64) {
        self.heard = None;
        self.wall = Instant::now().checked_sub(Duration::from_secs_f64(t.max(0.0))).or(Some(Instant::now()));
    }
}

/// What the window shows of the player.
#[derive(Clone, Debug, Default)]
pub struct News {
    /// A new picture.
    pub picture: bool,
    pub moved: bool,
    /// Playing began, ended or waits.
    pub state: bool,
    pub plan: bool,
    pub error: Option<String>,
}

pub struct Player {
    sh: Arc<Shared>,
    t: f64,
    duration: f64,
    run: Option<(Arc<Run>, JoinHandle<()>)>,
    waiting: bool,
    pub pic: Option<Pixmap>,
    pub plan: Option<Arc<Plan>>,
    stage: (u32, u32),
    /// The still picture lacks something that is prepared by now.
    stale: bool,
}

impl Player {
    pub fn new(waker: Waker) -> Player {
        let sh = Arc::new(Shared {
            want: Mutex::default(),
            asked: Condvar::new(),
            plan: Mutex::default(),
            planned: Condvar::new(),
            frame: Mutex::default(),
            spare: Mutex::default(),
            error: Mutex::default(),
            waker,
        });
        for (name, f) in [("capture-plan", planner as fn(Arc<Shared>)), ("capture-still", stills)] {
            let s = sh.clone();
            let _ = std::thread::Builder::new().name(name.into()).spawn(move || f(s));
        }
        let s = Arc::downgrade(&sh);
        preview::on_change(move || {
            if let Some(s) = s.upgrade() {
                s.ask(|w| w.plan = true);
            }
        });
        Player { sh, t: 0.0, duration: 0.0, run: None, waiting: false, pic: None, plan: None, stage: (0, 0), stale: false }
    }

    pub fn playing(&self) -> bool {
        self.run.is_some()
    }

    /// Playing, but a piece is not rendered yet.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    pub fn time(&self) -> f64 {
        self.t
    }

    /// The project as it is now, after a change or when it opens.
    pub fn show(&mut self, p: Arc<Project>) {
        self.duration = p.duration();
        self.t = self.t.min(self.duration);
        let t = self.t;
        preview::clear_failures();
        self.sh.ask(|w| {
            w.project = Some(p);
            w.epoch += 1;
            (w.t, w.plan, w.still) = (t, true, true);
        });
        self.again();
    }

    /// The stage's size in device pixels.
    pub fn set_stage(&mut self, w: u32, h: u32) {
        if (w, h) == self.stage || w < 2 || h < 2 {
            return;
        }
        self.stage = (w, h);
        self.sh.ask(|q| {
            q.stage = (w, h);
            (q.plan, q.still) = (true, true);
        });
        self.again();
    }

    fn again(&mut self) {
        if self.playing() {
            self.stop();
            self.play();
        }
    }

    pub fn seek(&mut self, t: f64) {
        self.t = t.clamp(0.0, self.duration.max(0.0));
        let t = self.t;
        self.sh.ask(|w| (w.t, w.plan, w.still) = (t, true, true));
        self.again();
    }

    pub fn play(&mut self) {
        if self.playing() || self.duration <= 0.0 || self.stage.0 == 0 {
            return;
        }
        if self.t >= self.duration - 0.05 {
            self.t = 0.0;
        }
        let run = Arc::new(Run { stop: AtomicBool::new(false), child: Mutex::new(None), going: Mutex::new(Going { t: self.t, ..Going::default() }), bell: Condvar::new() });
        let (sh, r, t, stage) = (self.sh.clone(), run.clone(), self.t, self.stage);
        let epoch = {
            let mut w = lock(&sh.want);
            (w.t, w.still) = (t, false);
            w.epoch
        };
        if let Ok(j) = std::thread::Builder::new().name("capture-play".into()).spawn(move || play(&sh, &r, t, stage, epoch)) {
            self.run = Some((run, j));
        }
    }

    fn stop(&mut self) {
        if let Some((r, j)) = self.run.take() {
            r.end();
            let _ = j.join();
        }
        self.waiting = false;
    }

    pub fn pause(&mut self) {
        if self.playing() {
            self.stop();
            let t = self.t;
            self.sh.ask(|w| (w.t, w.plan) = (t, true));
        }
    }

    pub fn toggle(&mut self) {
        if self.playing() {
            self.pause();
        } else {
            self.play();
        }
    }

    /// What happened since the last call; the loop calls it when woken.
    pub fn news(&mut self) -> News {
        let mut n = News { error: lock(&self.sh.error).take(), ..News::default() };
        if let Some(p) = lock(&self.sh.frame).take() {
            if let Some(old) = self.pic.replace(p) {
                self.sh.recycle(old);
            }
            n.picture = true;
        }
        let epoch = lock(&self.sh.want).epoch;
        if let Some(p) = self.sh.latest(epoch) {
            n.plan = !self.plan.as_ref().is_some_and(|q| Arc::ptr_eq(q, &p));
            if let Some(old) = self.plan.replace(p.clone()) {
                self.stale |= n.plan && finished(&old.pending, &p.pending, self.t);
            }
        }
        if let Some((r, _)) = &self.run {
            let g = *lock(&r.going);
            n.moved = g.t != self.t;
            n.state = g.waiting != self.waiting || g.ended;
            (self.t, self.waiting) = (g.t.min(self.duration), g.waiting);
            if g.ended {
                self.stop();
            }
        }
        if self.stale && !self.playing() {
            self.stale = false;
            let t = self.t;
            self.sh.ask(|w| (w.t, w.still) = (t, true));
        }
        if n.plan {
            if let Some(e) = self.plan.as_ref().and_then(|p| p.error.clone()) {
                n.error.get_or_insert(e);
            }
        }
        n
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
        self.sh.ask(|w| w.quit = true);
        preview::close();
    }
}

/// Something the picture at `t` waited for (a graphic, a stabilized copy) is no
/// longer in the list: the picture can be made again, with it.
fn finished(before: &[Pending], now: &[Pending], t: f64) -> bool {
    before.iter().any(|p| !now.contains(p) && p.ranges.iter().any(|(a, b)| (*a..*b).contains(&t)))
}

/// Keeps the plan up to date: what is rendered, and what renders next.
fn planner(sh: Arc<Shared>) {
    loop {
        let (p, epoch, t, stage) = {
            let mut w = lock(&sh.want);
            loop {
                if w.quit {
                    return;
                }
                if w.plan && w.stage.0 > 0 {
                    if let Some(p) = w.project.clone() {
                        w.plan = false;
                        break (p, w.epoch, w.t, w.stage.0);
                    }
                }
                w = sh.asked.wait(w).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let plan = Arc::new(preview::plan(&p, t, stage, AHEAD, true));
        // The editor may have closed meanwhile.
        if lock(&sh.want).quit {
            preview::close();
            return;
        }
        *lock(&sh.plan) = Some((epoch, plan));
        sh.planned.notify_all();
        sh.waker.wake();
        std::thread::sleep(PLAN_EVERY);
    }
}

/// Makes the still pictures; of several asked for, the last.
fn stills(sh: Arc<Shared>) {
    loop {
        let (p, epoch, t, stage) = {
            let mut w = lock(&sh.want);
            loop {
                if w.quit {
                    return;
                }
                if w.still && w.stage.0 > 0 {
                    if let Some(p) = w.project.clone() {
                        w.still = false;
                        break (p, w.epoch, w.t, w.stage);
                    }
                }
                w = sh.asked.wait(w).unwrap_or_else(PoisonError::into_inner);
            }
        };
        if p.duration() <= 0.0 {
            continue;
        }
        let made = preview::frame(&p, t, stage.0.min(preview::PROXY_SIDE), false).map_err(|e| e.to_string()).and_then(|jpg| decode(&jpg));
        // An older project's picture is no use; a passed playhead's is, while
        // the next one is made.
        if lock(&sh.want).epoch != epoch {
            continue;
        }
        match made {
            Ok(pic) => sh.put(pic),
            Err(e) => sh.fail(e),
        }
    }
}

/// A JPEG as a picture to paint.
pub fn decode(jpg: &[u8]) -> Result<Pixmap, String> {
    let img = image::load_from_memory(jpg).map_err(|e| e.to_string())?.to_rgba8();
    let size = IntSize::from_wh(img.width(), img.height()).ok_or("no picture")?;
    Pixmap::from_vec(img.into_raw(), size).ok_or_else(|| "no picture".into())
}

fn piece_at(list: &[PieceState], t: f64) -> usize {
    list.iter().position(|p| t < p.to - 1e-6).unwrap_or(list.len().saturating_sub(1))
}

fn play(sh: &Arc<Shared>, run: &Arc<Run>, from: f64, stage: (u32, u32), epoch: u64) {
    let mut sink = sink::open(&Spec::from_env(), RATE, BUFFER_MS).map_err(|e| eprintln!("lite-capture: no sound ({e}), the picture plays alone")).ok();
    let mut t = from;
    while !run.stopped() {
        let Some(plan) = ready(sh, run, t, epoch) else { break };
        let went = stretch(sh, run, &plan, t, stage, epoch, sink.take());
        sink = went.1;
        t = went.0;
        lock(&run.going).t = t;
        if t >= plan.duration - 1e-3 {
            break;
        }
    }
    if !run.stopped() {
        lock(&run.going).ended = true;
        sh.waker.wake();
    }
}

/// Waits until picture and sound at `t` are rendered.
fn ready(sh: &Shared, run: &Run, t: f64, epoch: u64) -> Option<Arc<Plan>> {
    let mut asked = false;
    loop {
        if run.stopped() {
            return None;
        }
        if let Some(p) = sh.latest(epoch) {
            let (v, a) = (p.video.get(piece_at(&p.video, t))?, p.audio.get(piece_at(&p.audio, t))?);
            if v.state == Ready::Failed || a.state == Ready::Failed {
                return None;
            }
            if preview::piece_file(&v.key, "h264").is_some() && preview::piece_file(&a.key, "wav").is_some() {
                lock(&run.going).waiting = false;
                sh.waker.wake();
                return Some(p);
            }
        }
        if !std::mem::replace(&mut asked, true) {
            lock(&run.going).waiting = true;
            sh.waker.wake();
            sh.ask(|w| (w.t, w.plan) = (t, true));
        }
        let g = lock(&sh.plan);
        // The time limit only notices a stop.
        let _ = sh.planned.wait_timeout(g, Duration::from_millis(200));
    }
}

/// Seconds shared between threads.
struct Moment(AtomicU64);

impl Moment {
    fn new(t: f64) -> Moment {
        Moment(AtomicU64::new(t.to_bits()))
    }
    fn get(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Acquire))
    }
    fn set(&self, t: f64) {
        self.0.store(t.to_bits(), Ordering::Release);
    }
}

/// Plays from `t` over the pieces that are rendered. Where it got, and the
/// sink back.
fn stretch(sh: &Arc<Shared>, run: &Arc<Run>, plan: &Arc<Plan>, t: f64, stage: (u32, u32), epoch: u64, sink: Option<Box<dyn Sink>>) -> (f64, Option<Box<dyn Sink>>) {
    let first = piece_at(&plan.video, t);
    let from = plan.video[first].from;
    let fps = plan.fps.max(1);
    let skip = (((t - from) * fps as f64).round() as u32).min(preview::frames_of(plan.video[first].to - from, fps) - 1);
    let base = from + skip as f64 / fps as f64;
    let (w, h) = stage;
    let spawned = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-f", "h264", "-framerate", &fps.to_string(), "-i", "pipe:0"])
        .args(["-vf", &format!("trim=start_frame={skip},scale={w}:{h}:flags=bilinear")])
        .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            sh.fail(e.to_string());
            return (plan.duration, sink);
        }
    };
    let (Some(into), Some(mut out)) = (child.stdin.take(), child.stdout.take()) else { return (plan.duration, sink) };
    *lock(&run.child) = Some(child);
    if run.stopped() {
        run.kill();
    }
    let fed = Arc::new(Moment::new(from));
    let feeder = {
        let (sh, run, plan, fed) = (sh.clone(), run.clone(), plan.clone(), fed.clone());
        std::thread::spawn(move || feed(&sh, &run, &plan, first, epoch, into, &fed))
    };
    let clock = Arc::new(Mutex::new(Clock::default()));
    // The sound starts with the first picture.
    let go = Arc::new(AtomicBool::new(false));
    // Where the sound ran out of pieces.
    let silent = Arc::new(Moment::new(f64::INFINITY));
    let sound = sink.map(|s| {
        let (sh, run, clock, go, silent) = (sh.clone(), run.clone(), clock.clone(), go.clone(), silent.clone());
        std::thread::spawn(move || hear(&sh, &run, s, base, epoch, &clock, &go, &silent))
    });
    let len = w as usize * h as usize * 4;
    let (mut n, mut shown, mut told) = (0u64, Instant::now(), Instant::now());
    let mut at = base;
    let mut cut = false;
    loop {
        let mut buf = sh.buffer(len);
        if out.read_exact(&mut buf).is_err() || run.stopped() {
            break;
        }
        at = base + n as f64 / fps as f64;
        if n == 0 {
            if sound.is_none() {
                lock(&clock).by_the_wall(base);
            }
            go.store(true, Ordering::Release);
            run.bell.notify_all();
        }
        n += 1;
        if at >= silent.get() {
            cut = true;
            break;
        }
        let mut late = 0.0;
        while !run.stopped() {
            let now = lock(&clock).now();
            late = now.map_or(-0.01, |c| c - at);
            if late >= 0.0 || n == 1 {
                break;
            }
            run.rest(Duration::from_secs_f64((-late).clamp(0.001, 0.1)));
        }
        if run.stopped() {
            break;
        }
        if late < 1.5 / fps as f64 || shown.elapsed() > LATEST {
            if let Some(p) = IntSize::from_wh(w, h).and_then(|s| Pixmap::from_vec(buf, s)) {
                shown = Instant::now();
                lock(&run.going).t = at;
                sh.put(p);
            }
        } else {
            let mut spare = lock(&sh.spare);
            if spare.len() < 3 {
                spare.push(buf);
            }
        }
        if told.elapsed() > Duration::from_secs(1) {
            told = Instant::now();
            sh.ask(|w| (w.t, w.plan) = (at, true));
        }
    }
    let end = if cut { at } else { fed.get() };
    // The last picture stays its time.
    while !run.stopped() && n > 0 && !cut {
        match lock(&clock).now() {
            Some(c) if c < end - 0.005 => {}
            _ => break,
        }
        run.rest(Duration::from_millis(10));
    }
    // The helpers of this stretch end with it, the playback goes on.
    silent.set(f64::NEG_INFINITY);
    go.store(true, Ordering::Release);
    run.bell.notify_all();
    drop(out);
    run.kill();
    if let Some(mut c) = lock(&run.child).take() {
        let _ = c.wait();
    }
    let _ = feeder.join();
    let sink = sound.and_then(|s| s.join().ok().flatten());
    if n == 0 && !run.stopped() {
        // A decoder that gives nothing will not give more the next time.
        sh.fail("ffmpeg: no picture".into());
        return (plan.duration, sink);
    }
    (if run.stopped() { at } else { end }, sink)
}

/// Hands the pieces to the decoder until one is not there; `fed` is where the
/// last one ends.
fn feed(sh: &Shared, run: &Run, plan: &Plan, first: usize, epoch: u64, mut into: ChildStdin, fed: &Moment) {
    for i in first.. {
        if run.stopped() {
            return;
        }
        // Another size or rate starts a stream of its own.
        let Some(now) = sh.latest(epoch).filter(|p| (p.width, p.height, p.fps) == (plan.width, plan.height, plan.fps)) else { return };
        let Some(piece) = now.video.get(i) else { return };
        let Some(data) = preview::piece_file(&piece.key, "h264").and_then(|f| std::fs::read(f).ok()) else { return };
        // Told first: the decoder may show it all before the write returns.
        let before = fed.get();
        fed.set(piece.to);
        if into.write_all(&data).is_err() {
            fed.set(before);
            return;
        }
    }
}

/// Plays the sound's pieces from `t`, and keeps the clock.
#[allow(clippy::too_many_arguments)]
fn hear(sh: &Shared, run: &Run, mut sink: Box<dyn Sink>, t: f64, epoch: u64, clock: &Mutex<Clock>, go: &AtomicBool, silent: &Moment) -> Option<Box<dyn Sink>> {
    while !go.load(Ordering::Acquire) {
        if run.stopped() {
            return Some(sink);
        }
        run.rest(Duration::from_millis(20));
    }
    let over = || run.stopped() || silent.get() == f64::NEG_INFINITY;
    let (mut at, mut written) = (t, 0u64);
    let mut samples = Vec::with_capacity(CHUNK * 2);
    'pieces: loop {
        let Some(plan) = sh.latest(epoch) else { break };
        if at >= plan.duration - 1e-3 {
            break;
        }
        let piece = &plan.audio[piece_at(&plan.audio, at)];
        let Some(data) = preview::piece_file(&piece.key, "wav").and_then(|f| std::fs::read(f).ok()) else {
            // Not rendered yet: the picture stops here too.
            silent.set(at);
            break;
        };
        let skip = WAV_HEAD + ((at - piece.from) * RATE as f64).round().max(0.0) as usize * 4;
        for part in data.get(skip..).unwrap_or(&[]).chunks(CHUNK * 4) {
            if over() {
                break 'pieces;
            }
            samples.clear();
            samples.extend(part.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
            if sink.write(&samples).is_err() {
                lock(clock).by_the_wall(t + written as f64 / RATE as f64);
                return None;
            }
            written += samples.len() as u64 / 2;
            let heard = t + written.saturating_sub(sink.delay()) as f64 / RATE as f64;
            lock(clock).heard = Some((heard, Instant::now()));
        }
        at = piece.to;
    }
    if over() {
        let _ = sink.flush();
        return Some(sink);
    }
    let _ = sink.drain();
    // The picture goes on by the wall clock.
    lock(clock).by_the_wall(t + written as f64 / RATE as f64);
    Some(sink)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_piece_at_a_moment() {
        let p = |from: f64, to: f64| PieceState { from, to, key: String::new(), state: Ready::Idle, partial: false };
        let v = [p(0.0, 2.0), p(2.0, 4.0), p(4.0, 4.5)];
        assert_eq!([0.0, 1.99, 2.0, 4.4, 9.0].map(|t| piece_at(&v, t)), [0, 0, 1, 2, 2]);
    }

    #[test]
    fn a_picture_is_made_again_when_what_it_lacked_is_ready() {
        let g = |a: f64, b: f64| Pending { what: "graphic", label: "Title".into(), ranges: vec![(a, b)] };
        let (one, two) = (g(0.0, 3.0), g(5.0, 6.0));
        let both = [one.clone(), two.clone()];
        assert!(finished(&both, &[two], 1.0));
        assert!(!finished(&both, &[one], 1.0), "the other one, elsewhere on the timeline");
        assert!(!finished(&both, &both, 1.0));
        assert!(!finished(&both, &[], 3.0), "the graphic has ended there");
    }

    #[test]
    fn the_clock_follows_the_sound_and_then_the_wall() {
        let mut c = Clock::default();
        assert_eq!(c.now(), None);
        c.heard = Some((5.0, Instant::now()));
        assert!((c.now().unwrap() - 5.0).abs() < 0.05);
        c.heard = Some((5.0, Instant::now() - Duration::from_secs(9)));
        assert!(c.now().unwrap() < 5.4, "a sound card that stopped holds the picture");
        c.by_the_wall(7.0);
        assert!((c.now().unwrap() - 7.0).abs() < 0.05);
    }
}
