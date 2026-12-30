//! The encoder: ffmpeg as a child process reading NV12 frames on stdin.
//!
//! - Frames arrive in the encoder's native layout, so ffmpeg runs no scaler
//!   and no colour conversion: `libx264` takes NV12 directly, VA-API only
//!   uploads it.
//! - Frames arrive in a tiny Matroska stream ([`crate::mkv`]) with their own
//!   timestamps, so an unchanged screen sends nothing and costs nothing. A
//!   recording keeps those timestamps (variable frame rate).
//! - Keyframes are placed by time, not by frame count, so a recording stays
//!   seekable every `keyint_s` seconds even when frames are sparse.

use crate::Result;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backend {
    /// Software H.264. `preset` is an x264 preset (`ultrafast` … `medium`).
    X264 { preset: String },
    /// Hardware H.264 through a VA-API render node.
    Vaapi { device: PathBuf },
    /// Cisco's OpenH264, where ffmpeg has no libx264 (Fedora's ffmpeg-free).
    OpenH264,
}

impl Backend {
    /// What the window shows: "Intel GPU", "AMD GPU", "CPU (x264)".
    pub fn friendly(&self) -> String {
        match self {
            Backend::X264 { .. } => "CPU (x264)".into(),
            Backend::OpenH264 => "CPU (OpenH264)".into(),
            Backend::Vaapi { device } => {
                let vendor = device
                    .file_name()
                    .map(|n| Path::new("/sys/class/drm").join(n).join("device/vendor"))
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .unwrap_or_default();
                match vendor.trim() {
                    "0x8086" => "Intel GPU".into(),
                    "0x1002" => "AMD GPU".into(),
                    "0x10de" => "NVIDIA GPU".into(),
                    _ => "GPU".into(),
                }
            }
        }
    }

    pub fn label(&self) -> String {
        match self {
            Backend::X264 { preset } => format!("x264/{preset}"),
            Backend::OpenH264 => "openh264".into(),
            Backend::Vaapi { device } => format!("vaapi/{}", device.display()),
        }
    }
}

/// Where a sound track comes from: ffmpeg's `pulse` input (PulseAudio or
/// PipeWire's pulse server: microphone and desktop sound) or `alsa` (the
/// microphone on a desktop without a sound server).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioIn {
    pub format: &'static str,
    pub device: String,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub width: usize,
    pub height: usize,
    pub fps: u32,
    pub backend: Backend,
    /// Constant quality (x264 CRF, VA-API QP); lower is better.
    pub quality: u32,
    /// Keyframe interval in seconds.
    pub keyint_s: u32,
    /// Encoder threads; `None` lets the encoder decide.
    pub threads: Option<u32>,
    /// x264 tune (`zerolatency` drops lookahead and B-frames: far less CPU).
    pub tune: Option<String>,
    /// Output file (Matroska), or `None` to discard (benchmarks).
    pub out: Option<PathBuf>,
    /// Sound recorded alongside (microphone, desktop sound), each on its own
    /// track.
    pub audio: Vec<AudioIn>,
    /// Also (or only) a stream for live platforms.
    pub live: Option<Live>,
    /// Wall-clock origin of the video timestamps (µs since the Unix epoch).
    /// ffmpeg's pulse and alsa inputs stamp audio with the wall clock, so
    /// they are shifted by the same origin and every track shares one clock.
    pub ts_base_us: u64,
}

/// A live stream: FLV written to a pipe, from where [`crate::live`] sends it.
#[derive(Clone, Copy, Debug)]
pub struct Live {
    /// Its constant bitrate, which the recording beside it shares.
    pub kbps: u32,
    /// The pipe's descriptor in ffmpeg; [`Encoder::spawn`] sets it.
    pub fd: i32,
}

/// `[-]S.uuuuuu` for ffmpeg's duration options.
fn secs(us: u64) -> String {
    format!("-{}.{:06}", us / 1_000_000, us % 1_000_000)
}

/// The ffmpeg command line for `s`, without the program name.
pub fn args(s: &Settings) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostats", "-y"]
        .map(String::from)
        .to_vec();
    if let Backend::Vaapi { device } = &s.backend {
        a.extend(["-vaapi_device".into(), device.display().to_string()]);
    }
    if !s.audio.is_empty() {
        a.push("-copyts".into());
    }
    // Sound inputs first: ffmpeg opens its inputs in order, and the sound
    // starts only once its input is open (its timestamps are the wall clock,
    // so the order changes nothing else). After the picture they began up
    // to a second late.
    for src in &s.audio {
        a.extend(["-thread_queue_size", "1024", "-f", src.format].map(String::from));
        if src.format == "pulse" {
            a.extend(["-sample_rate", "48000", "-fragment_size", "3840", "-wallclock", "1"].map(String::from));
        }
        a.push("-itsoffset".into());
        a.push(secs(s.ts_base_us));
        a.extend(["-i".into(), src.device.clone()]);
    }
    // The Matroska header says all there is to know: no probing (it waited
    // for more frames, and a still screen sends none).
    a.extend(["-probesize", "32", "-analyzeduration", "0", "-thread_queue_size", "64", "-f", "matroska", "-i", "pipe:0"].map(String::from));
    let n = s.audio.len();
    // A live stream has one sound track: the only source, their mix, or silence
    // (platforms refuse a stream without sound).
    if s.live.is_some() && n == 0 {
        a.extend(["-re", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"].map(String::from));
    }
    if s.live.is_some() && n > 1 {
        let pads: String = (0..n).map(|i| format!("[{i}:a]aresample=async=1:first_pts=0[p{i}];")).collect();
        let ins: String = (0..n).map(|i| format!("[p{i}]")).collect();
        a.extend(["-filter_complex".into(), format!("{pads}{ins}amix=inputs={n}:duration=longest:normalize=0[mix]")]);
    }
    a.extend(["-map".into(), format!("{n}:v")]);
    match (&s.live, n) {
        (Some(_), 0) => a.extend(["-map", "1:a", "-ac", "2"].map(String::from)),
        (Some(_), 2..) => a.extend(["-map", "[mix]"].map(String::from)),
        _ => {}
    }
    // Every source on its own track; the finished file gets a mix first.
    for i in 0..n {
        a.extend(["-map".into(), format!("{i}:a")]);
    }
    if s.live.is_some() && n == 0 {
        a.extend(["-c:a", "aac", "-b:a", "96k"].map(String::from));
    }
    if !s.audio.is_empty() {
        // Silence from the segment's time 0 to where the sound starts (ffmpeg
        // opens it once running, a few tenths in), and over any gap: every
        // track starts with the picture, so segments join without a shift.
        // The mix, when there is one, is made of padded sounds already.
        for i in 0..n {
            let at = i + (s.live.is_some() && n > 1) as usize;
            a.extend([format!("-filter:a:{at}"), "aresample=async=1:first_pts=0".into()]);
        }
        a.extend(["-c:a", "aac", "-b:a", "160k", "-ar", "48000"].map(String::from));
    }
    a.extend(["-fps_mode", "passthrough"].map(String::from));
    // Keep the input's microsecond clock. Left alone, ffmpeg encodes in
    // 1/(frame rate it guessed from the first frames), which merges frames a
    // few ms apart into one timestamp. Only the picture: a mix of sounds has no
    // input clock, and ffmpeg gives up on it.
    a.extend(["-enc_time_base:v", "-1"].map(String::from));
    let k = s.keyint_s.max(1);
    // A generous frame cap; the time rule below places the real keyframes.
    let g = (s.fps * k).to_string();
    let cbr = |k: u32| ["-b:v".to_string(), format!("{k}k"), "-maxrate".into(), format!("{k}k"), "-bufsize".into(), format!("{}k", 2 * k)];
    match &s.backend {
        Backend::X264 { preset } => {
            a.extend(["-c:v", "libx264", "-preset", preset].map(String::from));
            if let Some(t) = &s.tune {
                a.extend(["-tune".into(), t.clone()]);
            }
            match s.live {
                Some(l) => {
                    a.extend(cbr(l.kbps));
                    a.extend(["-x264-params", "nal-hrd=cbr"].map(String::from));
                }
                None => a.extend(["-crf".into(), s.quality.to_string()]),
            }
            a.extend(["-g", &g, "-pix_fmt", "nv12"].map(String::from));
        }
        Backend::OpenH264 => {
            // Bitrate only: about 0.1 bit a pixel at "balanced" (quality 22),
            // twice that at 18, half at 27; it takes planar 4:2:0.
            let bpp = 0.1 * 2f64.powf((22.0 - s.quality as f64) / 4.5);
            let kbps = s.live.map_or(((s.width * s.height) as f64 * s.fps as f64 * bpp / 1000.0).clamp(300.0, 20_000.0) as u32, |l| l.kbps);
            a.extend(["-c:v".into(), "libopenh264".into(), "-b:v".into(), format!("{kbps}k"), "-g".into(), g.clone(), "-pix_fmt".into(), "yuv420p".into()]);
        }
        Backend::Vaapi { .. } => {
            // No B-frames, as with x264's zerolatency: decode order is
            // display order, so the recording's join can set dts = pts.
            a.extend(["-vf", "format=nv12,hwupload", "-c:v", "h264_vaapi", "-bf", "0"].map(String::from));
            match s.live {
                Some(l) => {
                    a.extend(["-rc_mode".into(), "CBR".into()]);
                    a.extend(cbr(l.kbps));
                }
                None => a.extend(["-rc_mode".into(), "CQP".into(), "-qp".into(), s.quality.to_string()]),
            }
            a.extend(["-g".into(), g]);
        }
    }
    a.extend(["-force_key_frames".into(), format!("expr:gte(t,n_forced*{k})")]);
    if let Some(t) = s.threads {
        a.extend(["-threads".into(), t.to_string()]);
    }
    a.extend(["-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"].map(String::from));
    if let Some(l) = s.live {
        // One encode for both; the file keeps every source on its own track.
        let stream = format!("[f=flv:flvflags=no_duration_filesize:flush_packets=1:select=\\'v,a:0\\']pipe:{}", l.fd);
        let file = s.out.as_ref().map(|p| {
            let tracks = if n == 0 { "v".to_string() } else { std::iter::once("v".into()).chain((0..n).map(|i| format!("a:{}", i + (n > 1) as usize))).collect::<Vec<_>>().join(",") };
            format!("[f=matroska:select=\\'{tracks}\\']{}|", tee_escape(&p.display().to_string()))
        });
        a.extend(["-flags".into(), "+global_header".into(), "-f".into(), "tee".into(), file.unwrap_or_default() + &stream]);
        return a;
    }
    match &s.out {
        Some(p) => a.extend(["-f".into(), "matroska".into(), p.display().to_string()]),
        None => a.extend(["-f", "null", "-"].map(String::from)),
    }
    a
}

/// A file name for ffmpeg's `tee`, where `|`, quotes and brackets mean something.
fn tee_escape(s: &str) -> String {
    let mut v = String::new();
    for c in s.chars() {
        if matches!(c, '\\' | '\'' | '|' | '[' | ']' | ' ') {
            v.push('\\');
        }
        v.push(c);
    }
    v
}

/// What ffmpeg reports about itself while it runs (`-progress`, once a
/// second) and the last lines it printed to stderr.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Health {
    /// Video frames encoded so far.
    pub frame: u64,
    pub fps: f32,
    pub kbps: f32,
    pub bytes: u64,
    pub dropped: u64,
    pub duplicated: u64,
    pub speed: f32,
    pub errors: Vec<String>,
}

pub type SharedHealth = std::sync::Arc<std::sync::Mutex<Health>>;

pub struct Encoder {
    child: Child,
    stdin: Option<ChildStdin>,
    pub health: SharedHealth,
    /// The live stream, until [`Encoder::stream`] takes it.
    flv: Option<std::fs::File>,
    sent: u64,
    vfr: bool,
    /// The last timestamp sent: frames stay at least 1 ms apart.
    last_pts: Option<u64>,
}

fn spawn_readers(child: &mut Child, health: &SharedHealth) {
    use std::io::BufRead;
    if let Some(out) = child.stdout.take() {
        let h = health.clone();
        std::thread::Builder::new()
            .name("capture-ffprogress".into())
            .spawn(move || {
                for line in std::io::BufReader::new(out).lines().map_while(|l| l.ok()) {
                    let Some((k, v)) = line.split_once('=') else {
                        continue;
                    };
                    let v = v.trim();
                    let Ok(mut h) = h.lock() else { return };
                    match k {
                        "frame" => h.frame = v.parse().unwrap_or(h.frame),
                        "fps" => h.fps = v.parse().unwrap_or(h.fps),
                        "bitrate" => {
                            h.kbps = v.trim_end_matches("kbits/s").parse().unwrap_or(h.kbps)
                        }
                        "total_size" => h.bytes = v.parse().unwrap_or(h.bytes),
                        "drop_frames" => h.dropped = v.parse().unwrap_or(h.dropped),
                        "dup_frames" => h.duplicated = v.parse().unwrap_or(h.duplicated),
                        "speed" => h.speed = v.trim_end_matches('x').parse().unwrap_or(h.speed),
                        _ => {}
                    }
                }
            })
            .ok();
    }
    if let Some(err) = child.stderr.take() {
        let h = health.clone();
        std::thread::Builder::new()
            .name("capture-fflog".into())
            .spawn(move || {
                for line in std::io::BufReader::new(err).lines().map_while(|l| l.ok()) {
                    let line = line.trim().to_string();
                    if line.is_empty() {
                        continue;
                    }
                    let Ok(mut h) = h.lock() else { return };
                    if h.errors.len() >= 20 {
                        h.errors.remove(0);
                    }
                    h.errors.push(line);
                }
            })
            .ok();
    }
}

impl Encoder {
    pub fn spawn(ffmpeg: &Path, s: &Settings) -> Result<Self> {
        let mut s = s.clone();
        let mut pipe = None;
        if let Some(l) = &mut s.live {
            let (r, w) = high_pipe()?;
            l.fd = w.as_raw_fd();
            pipe = Some((r, w));
        }
        let s = &s;
        if std::env::var_os("CAPTURE_DEBUG").is_some() {
            eprintln!("capture: ffmpeg {}", args(s).join(" "));
        }
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-progress", "pipe:1", "-stats_period", "0.25"])
            .args(args(s))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some((_, w)) = &pipe {
            let fd = w.as_raw_fd();
            // SAFETY: only fcntl runs between fork and exec: the child keeps its end.
            unsafe {
                cmd.pre_exec(move || match libc::fcntl(fd, libc::F_SETFD, 0) {
                    -1 => Err(std::io::Error::last_os_error()),
                    _ => Ok(()),
                })
            };
        }
        let mut child = cmd.spawn()?;
        // Our copy of its end goes: the stream ends when ffmpeg does.
        let flv = pipe.map(|(r, _)| r.into());
        let health = SharedHealth::default();
        spawn_readers(&mut child, &health);
        let stdin = child.stdin.take();
        let mut e = Self { child, stdin, health, flv, sent: 0, vfr: true, last_pts: None };
        let stdin = e.stdin.as_mut().ok_or("no stdin")?;
        grow_pipe(stdin);
        stdin.write_all(&crate::mkv::header(s.width, s.height))?;
        Ok(e)
    }

    /// The live stream (FLV), to read on another thread.
    pub fn stream(&mut self) -> Option<std::fs::File> {
        self.flv.take()
    }

    /// Whether ffmpeg is still running.
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Send one frame shown from `pts_us` (microseconds since the start).
    ///
    /// The pixels are not copied: `vmsplice` hands their pages to the pipe
    /// and ffmpeg reads them from there. So the caller must not modify
    /// `frame` until [`Encoder::wait_drained`] returns.
    ///
    /// A frame less than 1 ms after the previous one is moved to 1 ms after
    /// it: the recording's Matroska files count in milliseconds, and two
    /// frames with one timestamp break the timing of the finished MP4.
    pub fn write(&mut self, pts_us: u64, frame: &[u8]) -> Result<()> {
        let pts_us = next_pts(self.last_pts, pts_us);
        self.last_pts = Some(pts_us);
        let stdin = self.stdin.as_mut().ok_or("encoder closed")?;
        let sent = stdin.write_all(&crate::mkv::frame_head(pts_us, frame.len())).and_then(|()| splice_all(stdin, frame));
        if let Err(e) = sent {
            return Err(if e.kind() == std::io::ErrorKind::BrokenPipe { self.why().into() } else { e.into() });
        }
        self.sent += 1;
        Ok(())
    }

    /// Why ffmpeg stopped, in its own words.
    pub fn why(&mut self) -> String {
        // It closed its input a moment before it ends, and says why in between.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while self.alive() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        let said = self.health.lock().map(|h| h.errors.join("\n")).unwrap_or_default();
        format!("the encoder stopped: {}", crate::editor::preview::short_error(&said))
    }

    /// Whether ffmpeg has read everything sent so far (the last frame may
    /// change again). Never waits.
    pub fn drained(&self) -> bool {
        let Some(stdin) = self.stdin.as_ref() else {
            return true;
        };
        let mut queued: libc::c_int = 0;
        // SAFETY: FIONREAD writes one int.
        unsafe { libc::ioctl(stdin.as_raw_fd(), libc::FIONREAD, &mut queued) != 0 || queued == 0 }
    }

    /// Block until ffmpeg has read everything sent so far, so the last frame
    /// may be modified again. Usually returns at once: ffmpeg reads a frame
    /// within a millisecond or two, and the next tick is 33 ms away.
    pub fn wait_drained(&self) {
        let Some(stdin) = self.stdin.as_ref() else {
            return;
        };
        let fd = stdin.as_raw_fd();
        loop {
            let mut queued: libc::c_int = 0;
            // SAFETY: FIONREAD writes one int.
            if unsafe { libc::ioctl(fd, libc::FIONREAD, &mut queued) } != 0 || queued == 0 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
    }

    /// Close the input and wait for ffmpeg to flush and exit.
    ///
    /// Audio inputs never end on their own, so once every frame sent has
    /// been encoded (ffmpeg's own count, from `-progress`) ffmpeg gets
    /// SIGINT, its signal for "finish the files and quit". Waiting for the
    /// count matters: SIGINT drops frames still queued in the encoder.
    pub fn finish(mut self) -> Result<ExitStatus> {
        drop(self.stdin.take());
        if self.vfr {
            let (mut last, mut since) = (u64::MAX, std::time::Instant::now());
            loop {
                let done = self.health.lock().map(|h| h.frame).unwrap_or(u64::MAX);
                // The encoder keeps its newest frame until the very end; the
                // caller's last frame is a spare copy (see `close_segment`).
                if done + 1 >= self.sent || matches!(self.child.try_wait(), Ok(Some(_))) {
                    break;
                }
                if done != last {
                    (last, since) = (done, std::time::Instant::now());
                } else if since.elapsed().as_secs() >= 3 {
                    break; // stalled: stop anyway
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        let wait = |child: &mut Child, ms: u64| -> Option<ExitStatus> {
            let t = std::time::Instant::now();
            while t.elapsed().as_millis() < ms as u128 {
                if let Ok(Some(s)) = child.try_wait() {
                    return Some(s);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            None
        };
        if let Some(s) = wait(&mut self.child, 150) {
            return Ok(s);
        }
        // SAFETY: signalling our own child.
        unsafe { libc::kill(self.child.id() as i32, libc::SIGINT) };
        if let Some(s) = wait(&mut self.child, 15_000) {
            return Ok(s);
        }
        let _ = self.child.kill();
        Ok(self.child.wait()?)
    }
}

/// A recording that failed leaves no ffmpeg behind (nor its sound inputs, which
/// never end on their own).
impl Drop for Encoder {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if self.alive() {
            // SAFETY: signalling our own child, which is not reaped yet.
            unsafe { libc::kill(self.child.id() as i32, libc::SIGINT) };
            let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while self.alive() && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

/// A pipe whose writing end has a high number: a low one could be where the
/// child puts something of its own.
fn high_pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: pipe2 fills two descriptors, which nobody else owns.
    let (r, w) = unsafe {
        if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
    };
    // SAFETY: a new descriptor for the same end.
    let high = unsafe { libc::fcntl(w.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 64) };
    if high < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: just made, owned by nobody else.
    Ok((r, unsafe { OwnedFd::from_raw_fd(high) }))
}

/// Move `data` into the pipe by reference (see [`Encoder::write`]).
fn splice_all(stdin: &ChildStdin, mut data: &[u8]) -> std::io::Result<()> {
    let fd = stdin.as_raw_fd();
    while !data.is_empty() {
        let iov = libc::iovec {
            iov_base: data.as_ptr() as *mut libc::c_void,
            iov_len: data.len(),
        };
        // SAFETY: the iovec points at `data`, which outlives the call; the
        // caller keeps the bytes unchanged until the pipe is drained.
        let n = unsafe { libc::vmsplice(fd, &iov, 1, 0) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            // Sandboxes refuse this call: the bytes are copied, as by any program.
            if matches!(e.raw_os_error(), Some(libc::EPERM | libc::ENOSYS)) {
                let mut pipe = stdin;
                return std::io::Write::write_all(&mut pipe, data);
            }
            return Err(e);
        }
        data = &data[n as usize..];
    }
    Ok(())
}

/// Raise the pipe buffer to the system maximum (1 MiB by default) so short
/// encoder stalls are absorbed instead of blocking the capture loop.
fn grow_pipe(stdin: &ChildStdin) {
    let max = std::fs::read_to_string("/proc/sys/fs/pipe-max-size")
        .ok()
        .and_then(|s| s.trim().parse::<libc::c_int>().ok())
        .unwrap_or(1 << 20);
    // SAFETY: fcntl on an fd we own; failure only leaves the default size.
    unsafe { libc::fcntl(stdin.as_raw_fd(), libc::F_SETPIPE_SZ, max) };
}

/// A VA-API render node that encodes H.264.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaNode {
    pub path: PathBuf,
    /// Integrated Intel GPU: always awake, the cheapest to use.
    pub intel: bool,
}

/// Whether ffmpeg can open an audio input: ten milliseconds read into
/// nothing. A device that fails here would end the whole recording, so the
/// session leaves it out and records without it.
pub fn audio_works(ffmpeg: &Path, src: &AudioIn) -> bool {
    Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "quiet", "-f", src.format])
        .args(if src.format == "pulse" { &["-fragment_size", "3840"][..] } else { &[][..] })
        .args(["-i", &src.device, "-t", "0.01", "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn va_try(ffmpeg: &Path, dev: &Path, rate: &[&str]) -> bool {
    Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "quiet", "-vaapi_device"])
        .arg(dev)
        .args(["-f", "lavfi", "-i", "color=c=black:s=256x144:d=0.2", "-vf", "format=nv12,hwupload", "-c:v", "h264_vaapi", "-rc_mode"])
        .args(rate)
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Every render node that can encode H.264, integrated GPU first. Each
/// probe starts ffmpeg: run it once, when a recording starts.
pub fn probe_vaapi(ffmpeg: &Path) -> Vec<VaNode> {
    let mut nodes: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("renderD"))).collect())
        .unwrap_or_default();
    nodes.sort_by_key(|p| (!is_intel(p), p.clone()));
    nodes.into_iter().filter(|dev| va_try(ffmpeg, dev, &["CQP"])).map(|path| VaNode { intel: is_intel(&path), path }).collect()
}

fn is_intel(node: &Path) -> bool {
    let Some(name) = node.file_name() else {
        return false;
    };
    let vendor = Path::new("/sys/class/drm").join(name).join("device/vendor");
    std::fs::read_to_string(vendor).is_ok_and(|v| v.trim() == "0x8086")
}

/// [`choose`] with its probes kept in `cache` between runs: they start
/// ffmpeg once per render node and once for its encoder list (a second or
/// more on an Atom), each time a recording starts. The answer holds while
/// ffmpeg (its size and time) and the render nodes stay the same.
pub fn choose_cached(ffmpeg: &Path, preset: &str, cache: &Path) -> Backend {
    let key = probe_key(ffmpeg);
    if let Some(b) = std::fs::read_to_string(cache).ok().and_then(|t| from_cache(&t, &key, preset)) {
        return b;
    }
    let b = choose(&probe_vaapi(ffmpeg), preset, list_encoders(ffmpeg).as_deref());
    if let Some(d) = cache.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(cache, to_cache(&b, &key));
    b
}

/// The encoder for a live stream beside `best`, the recordings' one: a stream
/// has a constant bitrate, which not every GPU offers. Kept in `cache` too.
pub fn for_live(ffmpeg: &Path, best: &Backend, preset: &str, cache: &Path) -> Backend {
    let Backend::Vaapi { device } = best else { return best.clone() };
    let key = probe_key(ffmpeg);
    if let Some(b) = std::fs::read_to_string(cache).ok().and_then(|t| from_cache(&t, &key, preset)) {
        return b;
    }
    let b = if va_try(ffmpeg, device, &["CBR", "-b:v", "1000k", "-maxrate", "1000k", "-bufsize", "2000k"]) { best.clone() } else { choose(&[], preset, list_encoders(ffmpeg).as_deref()) };
    let _ = std::fs::write(cache, to_cache(&b, &key));
    b
}

/// What the probes depend on: ffmpeg's file and the render nodes.
fn probe_key(ffmpeg: &Path) -> String {
    let exe = if ffmpeg.components().count() > 1 {
        Some(ffmpeg.to_path_buf())
    } else {
        std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(ffmpeg)).find(|f| f.is_file()))
    };
    let stamp = exe
        .and_then(|e| std::fs::metadata(&e).ok().map(|m| (e, m)))
        .map(|(e, m)| format!("{} {} {:?}", e.display(), m.len(), m.modified().ok()))
        .unwrap_or_default();
    let mut nodes: Vec<String> = std::fs::read_dir("/dev/dri")
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("renderD")).collect())
        .unwrap_or_default();
    nodes.sort();
    format!("{stamp} | {}", nodes.join(","))
}

fn to_cache(b: &Backend, key: &str) -> String {
    let kind = match b {
        Backend::X264 { .. } => "x264".to_string(),
        Backend::OpenH264 => "openh264".to_string(),
        Backend::Vaapi { device } => format!("vaapi {}", device.display()),
    };
    format!("{key}\n{kind}\n")
}

fn from_cache(text: &str, key: &str, preset: &str) -> Option<Backend> {
    let mut lines = text.lines();
    if lines.next()? != key {
        return None;
    }
    let kind = lines.next()?;
    Some(match kind {
        "x264" => Backend::X264 { preset: preset.into() },
        "openh264" => Backend::OpenH264,
        k => Backend::Vaapi { device: PathBuf::from(k.strip_prefix("vaapi ")?) },
    })
}

/// Pick a backend from probed nodes: the first one (integrated first), else
/// libx264 with `preset` (`ultrafast` on a slow CPU, `superfast` otherwise),
/// else OpenH264 when that is the H.264 encoder ffmpeg has (`encoders` is
/// `ffmpeg -encoders`' output; `None` when unknown).
pub fn choose(nodes: &[VaNode], preset: &str, encoders: Option<&str>) -> Backend {
    if let Some(n) = nodes.first() {
        return Backend::Vaapi { device: n.path.clone() };
    }
    let has = |name: &str| encoders.is_some_and(|e| e.split_whitespace().any(|w| w == name));
    if encoders.is_some() && !has("libx264") && has("libopenh264") {
        return Backend::OpenH264;
    }
    Backend::X264 { preset: preset.into() }
}

/// `ffmpeg -encoders`, to see which software H.264 encoder it has.
pub fn list_encoders(ffmpeg: &Path) -> Option<String> {
    let out = Command::new(ffmpeg).args(["-hide_banner", "-encoders"]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `pts` moved to at least 1 ms after `last`. Shifting by a whole millisecond
/// keeps two frames apart after rounding to milliseconds.
fn next_pts(last: Option<u64>, pts: u64) -> u64 {
    match last {
        Some(l) if pts < l + 1000 => l + 1000,
        _ => pts,
    }
}

/// Whether `ffmpeg` runs at all (the one runtime dependency of recording).
pub fn has_ffmpeg(ffmpeg: &Path) -> bool {
    Command::new(ffmpeg).arg("-version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(backend: Backend) -> Settings {
        Settings {
            width: 1024,
            height: 600,
            fps: 30,
            backend,
            quality: 23,
            keyint_s: 2,
            threads: None,
            tune: Some("zerolatency".into()),
            out: Some("/x/out.mkv".into()),
            audio: Vec::new(),
            live: None,
            ts_base_us: 0,
        }
    }

    #[test]
    fn a_live_stream_goes_to_the_pipe_and_the_file_keeps_its_tracks() {
        let mut s = base(Backend::X264 { preset: "superfast".into() });
        s.live = Some(Live { kbps: 4500, fd: 64 });
        s.out = Some("/x/it's a.mkv".into());
        let a = args(&s).join(" ");
        assert!(a.contains("-re -f lavfi -i anullsrc=r=48000:cl=stereo -map 0:v -map 1:a"), "{a}");
        assert!(a.contains("-b:v 4500k -maxrate 4500k -bufsize 9000k -x264-params nal-hrd=cbr") && !a.contains("-crf"));
        assert!(a.ends_with(r"-f tee [f=matroska:select=\'v\']/x/it\'s\ a.mkv|[f=flv:flvflags=no_duration_filesize:flush_packets=1:select=\'v,a:0\']pipe:64"), "{a}");
        s.audio = vec![AudioIn { format: "pulse", device: "mic".into() }, AudioIn { format: "pulse", device: "out".into() }];
        let a = args(&s).join(" ");
        assert!(a.contains("amix=inputs=2:duration=longest:normalize=0[mix] -map 2:v -map [mix] -map 0:a -map 1:a -filter:a:1 "), "{a}");
        assert!(a.contains(r"select=\'v,a:1,a:2\'"));
    }

    #[test]
    fn frames_stay_a_millisecond_apart() {
        assert_eq!(next_pts(None, 0), 0);
        assert_eq!(next_pts(Some(0), 63), 1000);
        assert_eq!(next_pts(Some(3_923_400), 3_923_900), 3_924_400);
        assert_eq!(next_pts(Some(1000), 1_269_000), 1_269_000);
    }

    #[test]
    fn x264_reads_nv12_without_conversion() {
        let a = args(&base(Backend::X264 { preset: "ultrafast".into() })).join(" ");
        assert!(a.contains("-f matroska -i pipe:0 -map 0:v -fps_mode passthrough -enc_time_base:v -1"));
        assert!(a.contains("-c:v libx264 -preset ultrafast -tune zerolatency -crf 23 -g 60 -pix_fmt nv12"));
        assert!(a.contains("-force_key_frames expr:gte(t,n_forced*2)"));
        assert!(a.ends_with("-f matroska /x/out.mkv"));
        assert!(!a.contains("scale"));
    }

    #[test]
    fn vaapi_only_uploads() {
        let a = args(&base(Backend::Vaapi { device: "/dev/dri/renderD128".into() })).join(" ");
        assert!(a.starts_with("-hide_banner -loglevel error -nostats -y -vaapi_device /dev/dri/renderD128 -probesize 32 -analyzeduration 0 -thread_queue_size 64 -f matroska"));
        assert!(a.contains("-vf format=nv12,hwupload -c:v h264_vaapi -bf 0 -rc_mode CQP -qp 23 -g 60"));
    }

    #[test]
    fn cache_keeps_the_choice_while_nothing_changed() {
        let v = Backend::Vaapi { device: "/dev/dri/renderD129".into() };
        let t = to_cache(&v, "k1");
        assert_eq!(from_cache(&t, "k1", "superfast"), Some(v));
        assert_eq!(from_cache(&t, "k2", "superfast"), None);
        // x264 takes the preset of this run (slow machine or not).
        let t = to_cache(&Backend::X264 { preset: "superfast".into() }, "k");
        assert_eq!(from_cache(&t, "k", "ultrafast"), Some(Backend::X264 { preset: "ultrafast".into() }));
        assert_eq!(from_cache(&to_cache(&Backend::OpenH264, "k"), "k", "x"), Some(Backend::OpenH264));
        assert_eq!(from_cache("k\nnonsense\n", "k", "x"), None);
    }

    #[test]
    fn audio_shares_the_video_clock() {
        let mut s = base(Backend::X264 { preset: "superfast".into() });
        s.audio = vec![AudioIn { format: "pulse", device: "mic".into() }, AudioIn { format: "alsa", device: "default".into() }];
        s.ts_base_us = 1_700_000_000_123_456;
        let a = args(&s).join(" ");
        assert!(a.contains("-copyts"));
        assert!(a.contains("-f pulse -sample_rate 48000 -fragment_size 3840 -wallclock 1 -itsoffset -1700000000.123456 -i mic"));
        assert!(a.contains("-f alsa -itsoffset -1700000000.123456 -i default"));
        assert!(a.contains("-map 2:v -map 0:a -map 1:a -filter:a:0 aresample=async=1:first_pts=0 -filter:a:1 aresample=async=1:first_pts=0 -c:a aac"));
        // Sound inputs open before the picture pipe.
        assert!(a.find("-i mic").unwrap() < a.find("-i pipe:0").unwrap());
    }

    #[test]
    fn the_first_node_records_else_x264() {
        let igpu = VaNode { path: "/dev/dri/renderD128".into(), intel: true };
        assert_eq!(choose(&[igpu.clone()], "ultrafast", None), Backend::Vaapi { device: igpu.path });
        assert_eq!(choose(&[], "ultrafast", None), Backend::X264 { preset: "ultrafast".into() });
        let fedora = " V....D libopenh264          OpenH264 H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10 (codec h264)\n V....D h264_vaapi";
        assert_eq!(choose(&[], "superfast", Some(fedora)), Backend::OpenH264);
        let full = " V....D libx264              libx264 H.264\n V....D libopenh264";
        assert!(matches!(choose(&[], "superfast", Some(full)), Backend::X264 { .. }));
        let a = args(&base(Backend::OpenH264)).join(" ");
        assert!(a.contains("-c:v libopenh264 -b:v 1580k -g 60 -pix_fmt yuv420p"), "{a}");
    }
}
