//! A recording: one capture thread that owns the screencopy connection, the
//! frame and the encoder.
//!
//! Per tick (absolute deadlines, [`crate::clock::Ticker`]):
//!
//! 1. wait until ffmpeg has read the previous frame (it was handed over by
//!    reference with `vmsplice`);
//! 2. ask the compositor what changed (screencopy damage) and convert only
//!    that;
//! 3. send the frame if anything changed, with its wall-clock timestamp.
//!
//! An unchanged screen sends nothing, so a recording costs almost nothing
//! while the user reads or talks. Pause closes the current file segment and
//! resume opens the next; stop joins them and writes the final MP4 with a
//! mixed audio track first and every source on its own track after it.

use crate::clock::Ticker;
use crate::encoder::{AudioIn, Backend, Encoder, Health, Settings};
use crate::nv12::{bgrx_into, Convert, Nv12};
use crate::scale::Scaler;
use crate::screen::{Changes, Screen};
use crate::{Rect, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    #[default]
    Screen,
    Region,
    Window,
}

impl SourceKind {
    pub fn parse(s: &str) -> SourceKind {
        match s {
            "region" | "area" => SourceKind::Region,
            "window" => SourceKind::Window,
            _ => SourceKind::Screen,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            SourceKind::Screen => "screen",
            SourceKind::Region => "region",
            SourceKind::Window => "window",
        }
    }
}

/// Everything a recording needs to start.
#[derive(Clone, Debug)]
pub struct Plan {
    pub source: SourceKind,
    /// Layout pixels: the region or the window's rectangle.
    pub rect: Option<Rect>,
    /// What the window is (kept in the recording's event log).
    pub window_title: Option<String>,
    pub fps: u32,
    /// Halve the resolution; `None` decides from the source size.
    pub half: Option<bool>,
    pub cursor: bool,
    pub audio: Vec<AudioIn>,
    /// Track names, in the order of `audio` ("mic", "desktop").
    pub audio_names: Vec<&'static str>,
    pub record_dir: PathBuf,
    /// Quality (QP for VA-API, CRF for x264); lower is better.
    pub quality: u32,
    /// The encoder, chosen once by the app ([`crate::encoder::choose`]).
    pub backend: Backend,
    /// ffmpeg's program (`ffmpeg` on the PATH).
    pub ffmpeg: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Marker {
    pub t_us: u64,
    pub label: String,
}

/// What the app can change while the recording runs.
#[derive(Default)]
pub struct Control {
    /// New source rectangle (the recorded window moved or resized).
    pub rect: Option<Rect>,
    pub paused: bool,
    pub stop: bool,
    pub markers: Vec<Marker>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Starting,
    Recording,
    Paused,
    Finishing,
    Done,
    Failed,
}

impl State {
    pub fn running(self) -> bool {
        !matches!(self, State::Done | State::Failed)
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub state: State,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub encoder: String,
    /// Recorded time (pauses excluded), microseconds.
    pub elapsed_us: u64,
    pub frames: u64,
    pub ticks: u64,
    pub late: u64,
    /// This thread's CPU over the last second, percent of one core.
    pub cpu: f32,
    pub encoder_cpu: f32,
    pub health: Health,
    pub error: Option<String>,
    /// The finished recording.
    pub output: Option<PathBuf>,
    pub started_at: u64,
    pub markers: usize,
}

pub struct Shared {
    pub ctl: Mutex<Control>,
    pub status: Mutex<Status>,
}

/// A running (or finished) recording.
pub struct Session {
    pub shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Session {
    /// Start recording on a thread of its own; `on_done` runs on it at the
    /// end (the app wakes its loop from there).
    pub fn start(plan: Plan, on_done: impl FnOnce(&Status) + Send + 'static) -> Result<Session> {
        let shared = Arc::new(Shared { ctl: Mutex::new(Control::default()), status: Mutex::new(Status { started_at: now_us() / 1000, ..Status::default() }) });
        let s2 = shared.clone();
        let thread = std::thread::Builder::new().name("capture-session".into()).spawn(move || {
            let r = run(&plan, &s2);
            let mut st = s2.status.lock().unwrap();
            match r {
                Ok(out) => {
                    st.output = Some(out);
                    st.state = State::Done;
                }
                Err(e) => {
                    st.error = Some(e.to_string());
                    st.state = State::Failed;
                }
            }
            let snapshot = st.clone();
            drop(st);
            on_done(&snapshot);
        })?;
        Ok(Session { shared, thread: Some(thread) })
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    pub fn stop(&self) {
        self.shared.ctl.lock().unwrap().stop = true;
    }

    pub fn set_paused(&self, p: bool) {
        self.shared.ctl.lock().unwrap().paused = p;
    }

    pub fn set_rect(&self, r: Rect) {
        self.shared.ctl.lock().unwrap().rect = Some(r);
    }

    pub fn marker(&self, label: String) {
        self.shared.ctl.lock().unwrap().markers.push(Marker { t_us: 0, label });
    }

    /// Waits for the thread (after it ended or was asked to stop).
    pub fn join(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn now_us() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(0)
}

fn thread_cpu() -> Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime fills `ts`.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

fn proc_cpu(pid: u32) -> Duration {
    let Ok(s) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return Duration::ZERO;
    };
    let Some(rest) = s.rsplit_once(')').map(|(_, r)| r) else {
        return Duration::ZERO;
    };
    let f: Vec<&str> = rest.split_whitespace().collect();
    let tick = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    // SAFETY: sysconf is always safe.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    Duration::from_millis((tick(11) + tick(12)) * 1000 / hz)
}

/// The source rectangle aligned for the scale step, inside the screen.
fn aligned(r: Rect, bounds: &Rect, step: u32) -> Rect {
    let r = r.intersect(bounds);
    let x = r.x & !1;
    let y = r.y & !1;
    let w = (r.right() - x) as u32 / step * step;
    let h = (r.bottom() - y) as u32 / step * step;
    Rect::new(x, y, w, h)
}

/// Fit `w×h` inside `fw×fh` keeping the aspect: `(x, y, w, h)`, all even.
fn fit(w: usize, h: usize, fw: usize, fh: usize) -> (usize, usize, usize, usize) {
    let s = (fw as f64 / w as f64).min(fh as f64 / h as f64);
    let dw = (((w as f64 * s) as usize) & !1).clamp(2, fw);
    let dh = (((h as f64 * s) as usize) & !1).clamp(2, fh);
    (((fw - dw) / 2) & !1, ((fh - dh) / 2) & !1, dw, dh)
}

fn blit(dst: &mut Nv12, src: &Nv12, x: usize, y: usize) {
    let dw = dst.w;
    let (dy, duv) = dst.planes_mut();
    let (sy, suv) = src.planes();
    for r in 0..src.h {
        dy[(y + r) * dw + x..][..src.w].copy_from_slice(&sy[r * src.w..][..src.w]);
    }
    for r in 0..src.h / 2 {
        duv[(y / 2 + r) * dw + x..][..src.w].copy_from_slice(&suv[r * src.w..][..src.w]);
    }
}

fn clear(f: &mut Nv12) {
    let (y, uv) = f.planes_mut();
    y.fill(16);
    uv.fill(128);
}

struct Segments {
    dir: PathBuf,
    stem: String,
    parts: Vec<PathBuf>,
    /// Each closed part's recorded time (µs): where the next one starts.
    lens: Vec<u64>,
}

impl Segments {
    fn next(&mut self) -> PathBuf {
        let p = self
            .dir
            .join(format!(".{}.part{}.mkv", self.stem, self.parts.len()));
        self.parts.push(p.clone());
        p
    }
}

/// A window of a new size: its frame, the scaler into the output, and
/// where it lands `(x, y, w, h)`.
type Stage = (Nv12, Scaler, (usize, usize, usize, usize));

fn run(plan: &Plan, sh: &Shared) -> Result<PathBuf> {
    let fps = plan.fps.clamp(5, 60);
    let mut screen = Screen::open(plan.cursor)?;
    let bounds = screen.bounds();
    let want = match plan.source {
        SourceKind::Screen => bounds,
        _ => plan.rect.ok_or("a region or window needs a rectangle")?,
    };
    let half = plan.half.unwrap_or(want.w > 2560 || want.h > 1600);
    let scale: u32 = if half { 2 } else { 1 };
    let step = 2 * scale;
    let mut src = aligned(want, &bounds, step);
    if src.is_empty() {
        return Err("the area to record is empty".into());
    }
    let (fw, fh) = ((src.w / scale) as usize, (src.h / scale) as usize);
    {
        let mut st = sh.status.lock().unwrap();
        st.width = fw as u32;
        st.height = fh as u32;
        st.fps = fps;
        st.encoder = plan.backend.friendly();
    }

    let mut frame = Nv12::new(fw, fh);
    let mut stage: Option<Stage> = None;
    let conv = |r: Rect| Convert {
        dx: (r.x as u32 / scale) as usize,
        dy: (r.y as u32 / scale) as usize,
        w: (r.w / scale) as usize,
        h: (r.h / scale) as usize,
        half: scale == 2,
        threads: 1,
        simd: true,
    };

    // Audio inputs that do not open are left out: the picture is still recorded.
    let (audio, audio_names): (Vec<AudioIn>, Vec<&'static str>) = plan
        .audio
        .iter()
        .zip(plan.audio_names.iter().copied().chain(std::iter::repeat("audio")))
        // All at once: each check is an ffmpeg start (a few tenths, more on
        // a slow CPU), and the recording waits for them.
        .zip(std::thread::scope(|sc| {
            let checks: Vec<_> = plan.audio.iter().map(|a| sc.spawn(|| crate::encoder::audio_works(&plan.ffmpeg, a))).collect();
            checks.into_iter().map(|h| h.join().unwrap_or(false)).collect::<Vec<bool>>()
        }))
        .filter(|((a, name), ok)| {
            if !ok {
                eprintln!("lite-capture: no sound from {name} ({} {}): recording without it", a.format, a.device);
            }
            *ok
        })
        .map(|(x, _)| x)
        .map(|(a, n)| (a.clone(), n))
        .unzip();

    std::fs::create_dir_all(&plan.record_dir)?;
    let dir = plan.record_dir.canonicalize().unwrap_or_else(|_| plan.record_dir.clone());
    let mut segs = Segments { dir, stem: chrono_stem(), parts: Vec::new(), lens: Vec::new() };
    // A slow CPU: x264 on one thread less than the cores, so the capture
    // thread keeps one.
    let threads = match &plan.backend {
        Backend::X264 { preset } if preset == "ultrafast" => Some((std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2) as u32).saturating_sub(1).max(1)),
        _ => None,
    };
    let settings = |out: PathBuf, base: u64| Settings {
        width: fw,
        height: fh,
        fps,
        backend: plan.backend.clone(),
        quality: plan.quality.clamp(10, 40),
        keyint_s: 2,
        threads,
        tune: Some("zerolatency".into()),
        out: Some(out),
        audio: audio.clone(),
        ts_base_us: base,
    };

    // First full frame, grabbed before ffmpeg starts: it opens the segment
    // at pts 0, the instant its recorded time starts (`base`, `seg_start`).
    let local = |src: &Rect| Rect::new(0, 0, src.w, src.h);
    {
        let px = screen.grab(src)?;
        bgrx_into(&mut frame, px, src.w as usize * 4, conv(local(&src)));
    }
    let mut base = now_us();
    let first_base = base;
    let mut seg_start = Instant::now();
    sh.status.lock().unwrap().state = State::Recording;
    let mut enc = Some(Encoder::spawn(&plan.ffmpeg, &settings(segs.next(), base))?);
    if let Some(e) = enc.as_mut() {
        e.write(0, &frame.data)?;
    }

    let mut ticker = Ticker::new(fps);
    let (mut frames, mut ticks, mut late) = (1u64, 0u64, 0u64);
    let mut elapsed_before = 0u64; // recorded time of closed segments
    let mut paused = false;
    let mut force = false;
    // Damage not grabbed yet (screen pixels), while ffmpeg reads the last frame.
    let mut dirty: Vec<Rect> = Vec::new();
    let mut cpu_mark = (Instant::now(), thread_cpu(), Duration::ZERO);
    let mut markers: Vec<Marker> = Vec::new();

    loop {
        let missed = ticker.wait();
        late += missed;
        ticks += 1 + missed;
        let rec_now = elapsed_before + if paused { 0 } else { seg_start.elapsed().as_micros() as u64 };

        // Commands.
        let (stop, want_pause, new_rect) = {
            let mut c = sh.ctl.lock().unwrap();
            for mut m in c.markers.drain(..) {
                m.t_us = rec_now;
                markers.push(m);
            }
            (c.stop, c.paused, c.rect.take())
        };
        if stop {
            break;
        }
        if want_pause != paused {
            if want_pause {
                let len = seg_start.elapsed().as_micros() as u64;
                elapsed_before += len;
                segs.lens.push(len);
                if let Some(mut e) = enc.take() {
                    close_segment(&mut e, &frame, base)?;
                    e.finish()?;
                }
                paused = true;
                sh.status.lock().unwrap().state = State::Paused;
            } else {
                // The screen as it is now opens the new segment at pts 0.
                if (src.w / scale) as usize == fw && (src.h / scale) as usize == fh {
                    let px = screen.grab(src)?;
                    bgrx_into(&mut frame, px, src.w as usize * 4, conv(local(&src)));
                    force = false;
                } else {
                    force = true;
                }
                let _ = screen.changes()?;
                dirty.clear();
                base = now_us();
                seg_start = Instant::now();
                let mut e = Encoder::spawn(&plan.ffmpeg, &settings(segs.next(), base))?;
                e.write(0, &frame.data)?;
                frames += 1;
                enc = Some(e);
                paused = false;
                sh.status.lock().unwrap().state = State::Recording;
            }
        }
        if let Some(r) = new_rect {
            let r = aligned(r, &bounds, step);
            if !r.is_empty() && r != src {
                src = r;
                force = true;
            }
        }
        if paused {
            // Nothing to grab; drop the damage that piles up meanwhile.
            let _ = screen.changes()?;
            dirty.clear();
            continue;
        }
        let Some(e) = enc.as_mut() else { continue };

        // Screen. ffmpeg may still be reading the last frame (while it starts,
        // or when it falls behind): the frame must not change until it has,
        // so the damage waits in `dirty` and the loop goes on hearing stop,
        // pause and markers. Waiting here instead counted ffmpeg's start-up
        // as recorded time and held a stop back for as long as ffmpeg stalled.
        let same_size = (src.w / scale) as usize == fw && (src.h / scale) as usize == fh;
        if let Changes::Rects(v) = screen.changes()? {
            dirty.extend(v.iter().map(|r| r.intersect(&src)).filter(|r| !r.is_empty()));
            if dirty.len() > 16 {
                dirty = vec![dirty.iter().fold(Rect::default(), |a, r| a.union(r))];
            }
        }
        let ready = e.drained();
        let rects: Vec<Rect> = if !ready {
            Vec::new()
        } else if force {
            dirty.clear();
            vec![local(&src)]
        } else {
            std::mem::take(&mut dirty)
                .into_iter()
                .map(|r| Rect::new(r.x - src.x, r.y - src.y, r.w, r.h).align_out(step as i32, &local(&src)))
                .filter(|r| !r.is_empty())
                .collect()
        };
        let changed = !rects.is_empty();
        if same_size {
            stage = None;
            for r in &rects {
                let px = screen.grab(Rect::new(r.x + src.x, r.y + src.y, r.w, r.h))?;
                bgrx_into(&mut frame, px, r.w as usize * 4, conv(*r));
            }
        } else if changed {
            // The window changed size: convert at its own size, then fit
            // it into the fixed output with black bars.
            let (sw, shh) = ((src.w / scale) as usize, (src.h / scale) as usize);
            let fresh = !matches!(&stage, Some((n, _, _)) if (n.w, n.h) == (sw, shh));
            if fresh {
                let place = fit(sw, shh, fw, fh);
                stage = Some((Nv12::new(sw, shh), Scaler::new(sw, shh, place.2, place.3), place));
                clear(&mut frame);
            }
            let (st, scaler, place) = stage.as_mut().unwrap();
            let px = screen.grab(src)?;
            bgrx_into(st, px, src.w as usize * 4, conv(local(&src)));
            let mut out = Nv12::new(place.2, place.3);
            scaler.run(st, &mut out);
            blit(&mut frame, &out, place.0, place.1);
        }
        if ready {
            force = false;
        }

        if changed {
            let pts = now_us().saturating_sub(base);
            e.write(pts, &frame.data)?;
            frames += 1;
        }
        if !e.alive() {
            let err = e.health.lock().unwrap().errors.join("\n");
            return Err(format!("the encoder stopped: {err}").into());
        }

        // Status, once a second.
        if cpu_mark.0.elapsed() >= Duration::from_secs(1) {
            let wall = cpu_mark.0.elapsed().as_secs_f32();
            let cpu = thread_cpu();
            let ecpu = proc_cpu(e.pid());
            let mut st = sh.status.lock().unwrap();
            st.cpu = (cpu - cpu_mark.1).as_secs_f32() / wall * 100.0;
            st.encoder_cpu = ecpu.saturating_sub(cpu_mark.2).as_secs_f32() / wall * 100.0;
            st.health = e.health.lock().unwrap().clone();
            cpu_mark = (Instant::now(), cpu, ecpu);
        }
        let mut st = sh.status.lock().unwrap();
        st.elapsed_us = rec_now;
        st.frames = frames;
        st.ticks = ticks;
        st.late = late;
        st.markers = markers.len();
    }

    // Finish.
    sh.status.lock().unwrap().state = State::Finishing;
    if let Some(mut e) = enc.take() {
        let len = seg_start.elapsed().as_micros() as u64;
        elapsed_before += len;
        segs.lens.push(len);
        let _ = close_segment(&mut e, &frame, base);
        let _ = e.finish();
    }
    sh.status.lock().unwrap().elapsed_us = elapsed_before;
    let out = finish_recording(&segs, audio.len(), &plan.ffmpeg, elapsed_before)?;
    let meta = serde_json::json!({
        "file": out.file_name().map(|n| n.to_string_lossy().to_string()),
        "created": now_us() / 1000,
        // The wall clock (µs since the epoch) at the file's time 0.
        "started_us": first_base,
        "duration_us": elapsed_before,
        "width": fw,
        "height": fh,
        "fps": fps,
        "source": plan.source,
        "window": plan.window_title,
        "audio": audio_names,
        "encoder": plan.backend.label(),
        "markers": markers,
    });
    std::fs::write(crate::library::sidecar(&out), serde_json::to_vec_pretty(&meta)?)?;
    if let Some(j) = crate::jpeg::Preview::new(320).jpeg(&frame, 75) {
        let _ = std::fs::write(crate::library::thumb(&out), j);
    }
    Ok(out)
}

/// Repeat the last frame at the end of a segment, so the video lasts as long
/// as its audio even when the screen stopped changing a while ago.
/// The frame goes twice: the encoder holds its newest frame until it
/// is torn down, so the second copy is the one it may drop.
fn close_segment(e: &mut Encoder, frame: &Nv12, base: u64) -> Result<()> {
    let t = now_us().saturating_sub(base);
    for pts in [t, t + 1000] {
        e.wait_drained();
        e.write(pts, &frame.data)?;
    }
    e.wait_drained();
    Ok(())
}

fn chrono_stem() -> String {
    // Local time without a date crate: ask libc.
    let t = (now_us() / 1_000_000) as libc::time_t;
    // SAFETY: localtime_r fills `tm`.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    format!(
        "Screen recording {:04}-{:02}-{:02} {:02}.{:02}.{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

fn ffmpeg_ok(ffmpeg: &Path, args: &[String]) -> Result<()> {
    let out = std::process::Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr)
            .trim()
            .to_string()
            .into())
    }
}

/// Join the segments and write `<stem>.mp4`: video copied, a mixed audio
/// track first (what players play), then each source untouched.
fn finish_recording(segs: &Segments, n_audio: usize, ffmpeg: &Path, recorded_us: u64) -> Result<PathBuf> {
    let parts: Vec<&PathBuf> = segs.parts.iter().filter(|p| p.exists()).collect();
    if parts.is_empty() {
        return Err("nothing was recorded".into());
    }
    let joined = if parts.len() == 1 {
        parts[0].clone()
    } else {
        let list = segs.dir.join(format!(".{}.parts.txt", segs.stem));
        // Each part lasts its recorded time: its sound runs on while ffmpeg
        // finishes the picture, and the next part would start that much later.
        let body: String = segs
            .parts
            .iter()
            .zip(segs.lens.iter().map(Some).chain(std::iter::repeat(None)))
            .filter(|(p, _)| p.exists())
            .filter_map(|(p, len)| Some((p.file_name()?, len)))
            .map(|(n, len)| {
                let mut e = format!("file '{}'\n", n.to_string_lossy().replace('\'', "'\\''"));
                if let Some(&us) = len {
                    // The closing frame sits a millisecond after the end.
                    let end = us as f64 / 1e6 + 0.002;
                    e.push_str(&format!("outpoint {end:.6}\nduration {end:.6}\n"));
                }
                e
            })
            .collect();
        std::fs::write(&list, body)?;
        let j = segs.dir.join(format!(".{}.joined.mkv", segs.stem));
        ffmpeg_ok(ffmpeg, &[
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            list.display().to_string(),
            "-map".into(),
            "0".into(),
            "-c".into(),
            "copy".into(),
            j.display().to_string(),
        ])?;
        let _ = std::fs::remove_file(&list);
        j
    };
    let out = unique(&segs.dir.join(format!("{}.mp4", segs.stem)));
    let mut a: Vec<String> = Vec::new();
    if n_audio > 0 {
        // The picture's time 0 stays the file's: the sound starts a little
        // later (ffmpeg opens it once running), and ffmpeg would otherwise
        // shift everything back by that much.
        a.push("-copyts".into());
    }
    a.extend([
        "-i".into(),
        joined.display().to_string(),
        "-map".into(),
        "0:v".into(),
    ]);
    match n_audio {
        0 => {}
        1 => a.extend(["-map", "0:a:0"].map(String::from)),
        n => {
            // Each source padded with silence back to the file's time 0
            // first: amix starts where its first input does, and the mix
            // came out a few tens of milliseconds ahead of the picture.
            let pads: String = (0..n).map(|i| format!("[0:a:{i}]aresample=async=1:first_pts=0[p{i}];")).collect();
            let ins: String = (0..n).map(|i| format!("[p{i}]")).collect();
            a.extend([
                "-filter_complex".into(),
                format!("{pads}{ins}amix=inputs={n}:duration=longest:normalize=0[mix]"),
                "-map".into(),
                "[mix]".into(),
            ]);
            for i in 0..n {
                a.extend(["-map".into(), format!("0:a:{i}")]);
            }
        }
    }
    a.extend(["-c:v", "copy"].map(String::from));
    // Matroska keeps no decode timestamps; without B-frames they equal the
    // presentation ones. Left to guess them, ffmpeg spaces them evenly from
    // a frame rate it estimates, and a recording of a mostly still screen
    // ended up a fraction of its real length.
    // The last frame lasts a millisecond: left alone, ffmpeg guesses its
    // duration and the file outlasts its recording by up to a few tenths.
    let bsf_at = a.len() + 1;
    a.extend(["-bsf:v", "setts=ts=PTS:dts=PTS:duration=if(eq(NEXT_PTS\\,NOPTS)\\,1\\,NEXT_PTS-PTS)"].map(String::from));
    if n_audio > 1 {
        a.extend(["-c:a:0", "aac", "-b:a:0", "192k"].map(String::from));
        for i in 1..=n_audio {
            a.extend([format!("-c:a:{i}"), "copy".into()]);
        }
        a.extend(["-disposition:a:0", "default"].map(String::from));
        for i in 1..=n_audio {
            a.extend([format!("-disposition:a:{i}"), "0".into()]);
        }
    } else if n_audio == 1 {
        a.extend(["-c:a", "copy"].map(String::from));
    }
    if n_audio > 0 {
        // The sound inputs run on while ffmpeg finishes the picture after
        // stop: the file ends with the recorded time.
        a.extend(["-to".into(), format!("{:.3}", recorded_us as f64 / 1e6 + 0.002)]);
    }
    a.extend(["-movflags", "+faststart"].map(String::from));
    a.push(out.display().to_string());
    if ffmpeg_ok(ffmpeg, &a).is_err() {
        // An ffmpeg older than NEXT_PTS (6.1): the guessed last duration.
        eprintln!("lite-capture: ffmpeg has no NEXT_PTS in setts; the last frame keeps a guessed length");
        a[bsf_at] = "setts=ts=PTS:dts=PTS".into();
        ffmpeg_ok(ffmpeg, &a)?;
    }
    for p in &segs.parts {
        let _ = std::fs::remove_file(p);
    }
    if parts.len() > 1 {
        let _ = std::fs::remove_file(&joined);
    }
    Ok(out)
}

fn unique(p: &Path) -> PathBuf {
    if !p.exists() {
        return p.to_path_buf();
    }
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    for i in 2.. {
        let c = p.with_file_name(format!("{stem} ({i}).{ext}"));
        if !c.exists() {
            return c;
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_letterboxes() {
        assert_eq!(fit(1000, 500, 800, 800), (0, 200, 800, 400));
        assert_eq!(fit(400, 800, 800, 400), (300, 0, 200, 400));
    }

    #[test]
    fn aligned_stays_inside_and_even() {
        let b = Rect::new(0, 0, 1920, 1080);
        let r = aligned(Rect::new(-11, 1001, 501, 300), &b, 4);
        assert_eq!(r, Rect::new(0, 1000, 488, 80));
        assert_eq!(r.x % 2, 0);
    }

    #[test]
    fn sources_parse() {
        assert_eq!(SourceKind::parse("area"), SourceKind::Region);
        assert_eq!(SourceKind::parse("window").name(), "window");
        assert_eq!(SourceKind::parse("whatever"), SourceKind::Screen);
    }
}
