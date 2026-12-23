//! The editor's preview, rendered by the export's own graph.
//!
//! The timeline is cut into pieces (2 s of picture, 10 s of sound). Each
//! piece is `compose()` for its range at the size of the preview, encoded
//! as raw H.264 (so pieces join into one stream for one decoder, see
//! the app's player) or WAV. A piece's name is the fingerprint of its
//! graph, inputs and output settings, so an edit re-renders only the pieces
//! whose graph changed and every other piece comes from the cache.
//!
//! The size and the frame rate follow what pieces cost on this machine
//! ([`super::level`]); [`close`] ends everything, so a closed editor uses
//! nothing.
//!
//! Two lanes of workers: the fast one renders pieces nearest the playhead
//! first and drops what a newer plan no longer needs; the slow one prepares
//! what pieces read (proxies, stabilized and denoised copies, HTML
//! graphics), which the export shares. A piece whose preparation is not
//! ready yet renders from the original (or without the graphic) and is
//! marked `partial`; once the preparation lands its fingerprint changes and
//! it renders again.

use super::compose::{audio_key, compose, esc_filter_path, even, Comp, Sources};
use super::level::Level;
use super::project::{Overlay, Project};
use super::{backend, h264, Work};
use crate::Result;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

pub const VIDEO_PIECE: f64 = 2.0;
pub const AUDIO_PIECE: f64 = 10.0;
/// Long side of a proxy. Previews up to this size read proxies.
pub const PROXY_SIDE: u32 = 960;
/// The preview cache is swept back under this size.
const CACHE_CAP: u64 = 3 << 30;
fn dir(what: &str) -> PathBuf {
    super::media::cache_dir().join(what)
}

/* ── preparations: proxies, derived media, graphics ─────────── */

#[derive(Clone, Debug)]
pub enum Prep {
    /// A small, keyframe-dense copy of a video for the preview.
    Proxy { src: PathBuf, out: PathBuf, w: u32, h: u32 },
    /// A stabilized copy (two passes of vid.stab).
    Stab { src: PathBuf, out: PathBuf },
    /// One audio stream, denoised, as WAV.
    Denoise { src: PathBuf, stream: u32, strength: f64, out: PathBuf },
    Graphic { p: Box<Project>, o: Box<Overlay>, out: PathBuf },
}

impl Prep {
    pub fn out(&self) -> &Path {
        match self {
            Prep::Proxy { out, .. }
            | Prep::Stab { out, .. }
            | Prep::Denoise { out, .. }
            | Prep::Graphic { out, .. } => out,
        }
    }
}

pub fn proxy_path(src: &Path) -> Option<PathBuf> {
    super::media::cache_key(src, &format!("proxy{PROXY_SIDE}.mp4"))
}
pub fn stab_path(src: &Path) -> Option<PathBuf> {
    super::media::cache_key(src, "stab.mkv")
}
pub fn denoise_path(src: &Path, stream: u32, strength: f64) -> Option<PathBuf> {
    super::media::cache_key(src, &format!("dn{stream}-{strength:.1}.wav"))
}

/// Proxy size for a `w`×`h` picture: long side at most `PROXY_SIDE`, or
/// `None` when the picture is already that small.
fn proxy_size(w: u32, h: u32) -> Option<(u32, u32)> {
    let long = w.max(h);
    if long <= PROXY_SIDE || w == 0 || h == 0 {
        return None;
    }
    let k = PROXY_SIDE as f64 / long as f64;
    Some((even(w as f64 * k).max(2), even(h as f64 * k).max(2)))
}

/// Something a preview or an export is waiting for, with the timeline
/// ranges it touches.
#[derive(Clone, Debug, PartialEq)]
pub struct Pending {
    pub what: &'static str,
    pub label: String,
    pub ranges: Vec<(f64, f64)>,
}

/// Where the pieces read from. `draft` reads proxies; preparations that
/// are not ready are returned in `preps` (with the earliest time that needs
/// them) and, unless they are proxies, in `pending`.
pub fn sources(p: &Project, draft: bool) -> (Sources, Vec<(Prep, f64)>, Vec<Pending>) {
    let mut src = Sources::default();
    let mut preps: Vec<(Prep, f64)> = Vec::new();
    let mut pending: Vec<Pending> = Vec::new();
    let want = |preps: &mut Vec<(Prep, f64)>, prep: Prep, at: f64| {
        if let Some(x) = preps.iter_mut().find(|(q, _)| q.out() == prep.out()) {
            x.1 = x.1.min(at);
        } else {
            preps.push((prep, at));
        }
    };
    for m in &p.media {
        let clips: Vec<_> = p.clips.iter().filter(|c| !c.ghost && c.media == m.id).collect();
        if clips.is_empty() {
            continue;
        }
        let first = clips.iter().map(|c| c.at).fold(f64::INFINITY, f64::min);
        let video = m.info.kind == "video" && m.info.has_video;
        // Proxy of the original.
        if draft && video {
            if let (Some((w, h)), Some(out)) = (proxy_size(m.info.width, m.info.height), proxy_path(&m.path)) {
                if out.is_file() {
                    src.video.insert(m.id.clone(), out);
                } else {
                    want(&mut preps, Prep::Proxy { src: m.path.clone(), out, w, h }, first);
                }
            }
        }
        // Stabilized copy (and its proxy).
        let stab: Vec<_> = clips.iter().filter(|c| c.fx.stabilize).collect();
        if video && !stab.is_empty() {
            if let Some(out) = stab_path(&m.path) {
                let at = stab.iter().map(|c| c.at).fold(f64::INFINITY, f64::min);
                if out.is_file() {
                    let mut use_path = out.clone();
                    if draft {
                        if let (Some((w, h)), Some(px)) = (proxy_size(m.info.width, m.info.height), proxy_path(&out)) {
                            if px.is_file() {
                                use_path = px;
                            } else {
                                want(&mut preps, Prep::Proxy { src: out.clone(), out: px, w, h }, at);
                            }
                        }
                    }
                    src.video.insert(format!("stab:{}", m.id), use_path);
                } else {
                    want(&mut preps, Prep::Stab { src: m.path.clone(), out }, at);
                    pending.push(Pending {
                        what: "stabilize",
                        label: m.label.clone(),
                        ranges: stab.iter().map(|c| (c.at, c.end())).collect(),
                    });
                }
            }
        }
        // Denoised sound, per stream and strength.
        let mut seen = HashSet::new();
        for c in clips.iter().filter(|c| c.fx.denoise > 0.0 && c.audio_track < m.info.audio_tracks) {
            let key = audio_key(c, &m.id);
            if !seen.insert(key.clone()) {
                continue;
            }
            let strength = (c.fx.denoise * 10.0).round() / 10.0;
            let Some(out) = denoise_path(&m.path, c.audio_track, strength) else { continue };
            if out.is_file() {
                src.audio.insert(key, (out, 0));
            } else {
                let same: Vec<_> = clips.iter().filter(|d| audio_key(d, &m.id) == key).collect();
                want(
                    &mut preps,
                    Prep::Denoise { src: m.path.clone(), stream: c.audio_track, strength, out },
                    c.at,
                );
                pending.push(Pending {
                    what: "denoise",
                    label: m.label.clone(),
                    ranges: same.iter().map(|d| (d.at, d.end())).collect(),
                });
            }
        }
    }
    let renderer = super::render::renderer().is_some();
    for o in p.overlays.iter().filter(|o| !o.ghost) {
        let out = super::render::cache_path(p, o);
        if out.is_file() {
            src.overlays.insert(o.id.clone(), out);
        } else if renderer {
            want(
                &mut preps,
                Prep::Graphic { p: Box::new(p.clone()), o: Box::new(o.clone()), out },
                o.at,
            );
            pending.push(Pending {
                what: "graphic",
                label: o.name.clone(),
                ranges: vec![(o.at, o.at + o.dur)],
            });
        }
    }
    (src, preps, pending)
}

fn ffmpeg(args: &[String]) -> Result<()> {
    let out = super::run_low(Command::new("ffmpeg").args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"]).args(args))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(short_error(&String::from_utf8_lossy(&out.stderr)).into())
    }
}

/// The line of an ffmpeg error worth showing: the first that says what
/// went wrong, without the filter instance addresses.
pub(crate) fn short_error(err: &str) -> String {
    let line = err
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("Error while") && !l.contains("Task finished") && !l.contains("Terminating thread"))
        .unwrap_or("ffmpeg failed");
    let mut s = String::new();
    let mut skip = false;
    for ch in line.chars() {
        match ch {
            '[' => skip = true,
            ']' if skip => skip = false,
            _ if !skip => s.push(ch),
            _ => {}
        }
    }
    let s = s.trim().to_string();
    if s.chars().count() > 160 {
        s.chars().take(157).collect::<String>() + "…"
    } else {
        s
    }
}

/// Write to a hidden part file next to `out`, then move it in place.
fn atomic(out: &Path, make: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let dir = out.parent().ok_or("no directory")?;
    std::fs::create_dir_all(dir)?;
    let ext = out.extension().and_then(|e| e.to_str()).unwrap_or("bin");
    let tmp = dir.join(format!(".{}.part.{ext}", uuid::Uuid::new_v4()));
    let r = make(&tmp).and_then(|_| Ok(std::fs::rename(&tmp, out)?));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

pub fn run_prep(prep: &Prep) -> Result<()> {
    if prep.out().is_file() {
        return Ok(());
    }
    match prep {
        Prep::Proxy { src, out, w, h } => atomic(out, |tmp| {
            let s = |v: &str| v.to_string();
            let (mut a, pix, coder) = h264(backend(), 23, "superfast", (*w, *h, 30));
            a.extend([s("-i"), src.display().to_string(), s("-map"), s("0:v:0"), s("-an"), s("-sn")]);
            a.extend([s("-fps_mode"), s("passthrough"), s("-vf"), format!("scale={w}:{h},{pix}")]);
            a.extend(coder);
            // A keyframe every ten frames: clips start anywhere.
            a.extend([s("-g"), s("10"), tmp.display().to_string()]);
            ffmpeg(&a)
        }),
        Prep::Stab { src, out } => atomic(out, |tmp| {
            let trf = tmp.with_extension("trf");
            let r = (|| {
                let s = |v: &str| v.to_string();
                let t = esc_filter_path(&trf);
                ffmpeg(&[
                    s("-i"),
                    src.display().to_string(),
                    s("-map"),
                    s("0:v:0"),
                    s("-vf"),
                    format!("vidstabdetect=shakiness=6:accuracy=12:result='{t}'"),
                    s("-f"),
                    s("null"),
                    s("-"),
                ])?;
                let (pre, pix, coder) = h264(backend(), 17, "veryfast", (1920, 1080, 30));
                let a = [
                    s("-i"),
                    src.display().to_string(),
                    s("-map"),
                    s("0:v:0"),
                    s("-an"),
                    s("-vf"),
                    format!("vidstabtransform=input='{t}':smoothing=15:zoom=0:optzoom=1,unsharp=5:5:0.6,{pix}"),
                ]
                .into_iter()
                .chain(coder)
                .chain([tmp.display().to_string()])
                .collect::<Vec<_>>();
                ffmpeg(&[pre, a].concat())
            })();
            let _ = std::fs::remove_file(&trf);
            r
        }),
        Prep::Denoise { src, stream, strength, out } => atomic(out, |tmp| {
            let nr = 6.0 + 30.0 * strength.clamp(0.0, 1.0);
            ffmpeg(&[
                "-i".into(),
                src.display().to_string(),
                "-map".into(),
                format!("0:a:{stream}"),
                "-af".into(),
                format!("afftdn=nr={nr:.1}:nf=-50:tn=1"),
                "-c:a".into(),
                "pcm_s16le".into(),
                "-ar".into(),
                "48000".into(),
                "-f".into(),
                "wav".into(),
                tmp.display().to_string(),
            ])
        }),
        Prep::Graphic { p, o, .. } => super::render::render_cached(p, o, &mut |_| true).map(|_| ()),
    }
}

/* ── pieces ─────────────────────────────────────────────────── */

#[derive(Clone, Debug)]
pub enum Piece {
    /// `size` and `fps` of the preview; `own` is the project's rate.
    Video { comp: Comp, out: PathBuf, size: (u32, u32), fps: u32, own: u32 },
    Audio { comp: Comp, out: PathBuf, len: f64 },
}

impl Piece {
    pub fn out(&self) -> &Path {
        match self {
            Piece::Video { out, .. } | Piece::Audio { out, .. } => out,
        }
    }
}

/// Frames of a piece of `len` seconds: always exactly these.
pub fn frames_of(len: f64, fps: u32) -> u32 {
    ((len * fps as f64).round() as u32).max(1)
}

/// Render one piece now (in the calling thread).
pub fn render_piece(piece: &Piece) -> Result<()> {
    if piece.out().is_file() {
        return Ok(());
    }
    let work = Work::new("pv")?;
    atomic(piece.out(), |tmp| match piece {
        Piece::Video { comp, size, fps, .. } => {
            let (mut a, pix, coder) = h264(backend(), 26, "ultrafast", (size.0, size.1, *fps));
            let mut c = comp.clone();
            // The player counts frames: a piece never has one less.
            c.script.push_str(&format!(";[vmain]tpad=stop=2:stop_mode=clone,{pix}[pv]"));
            let script = c.materialize(&work.0)?;
            a.extend(c.input_args(&work.0));
            a.extend(["-filter_complex_script", &script.display().to_string(), "-map", "[pv]", "-an"].map(String::from));
            a.extend(["-frames:v".into(), frames_of(c.duration, *fps).to_string()]);
            a.extend(coder);
            a.extend(["-g", "100000", "-f", "h264", &tmp.display().to_string()].map(String::from));
            ffmpeg(&a)
        }
        Piece::Audio { comp, len, .. } => {
            if comp.aout.is_none() {
                return Ok(std::fs::write(tmp, silence(*len))?);
            }
            let mut c = comp.clone();
            c.script.push_str(&format!(";[amain]apad=whole_dur={len:.3}[pa]"));
            let script = c.materialize(&work.0)?;
            let mut a = c.input_args(&work.0);
            a.extend(["-filter_complex_script", &script.display().to_string(), "-map", "[pa]", "-t", &format!("{len:.3}")].map(String::from));
            a.extend(["-c:a", "pcm_s16le", "-ar", "48000", "-ac", "2", "-bitexact", "-f", "wav", &tmp.display().to_string()].map(String::from));
            ffmpeg(&a)
        }
    })?;
    swept();
    Ok(())
}

/// `len` seconds of 48 kHz stereo silence as WAV.
pub fn silence(len: f64) -> Vec<u8> {
    let data = (len.max(0.0) * 48000.0).round() as u32 * 4;
    let mut v = super::voice::wav_head(data, 48000, 2);
    v.resize(v.len() + data as usize, 0);
    v
}

/// The project at the preview's size and rate: everything in a project is
/// relative to the canvas and in seconds, so only these change.
pub fn scaled(p: &Project, w: u32, fps: u32) -> Project {
    let mut q = p.clone();
    let w = w.clamp(160, p.width.max(160)).min(p.width);
    q.width = even(w as f64).max(2);
    q.height = even(w as f64 * p.height as f64 / p.width.max(1) as f64).max(2);
    q.fps = fps.min(p.fps).max(1);
    q
}

/* ── the plan ───────────────────────────────────────────────── */

/// How far a piece is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ready {
    Ready,
    Busy,
    Queued,
    /// Not asked for yet.
    #[default]
    Idle,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PieceState {
    pub from: f64,
    pub to: f64,
    pub key: String,
    pub state: Ready,
    /// Rendered without something still being prepared.
    pub partial: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration: f64,
    pub video: Vec<PieceState>,
    pub audio: Vec<PieceState>,
    pub pending: Vec<Pending>,
    pub preparing: usize,
    pub error: Option<String>,
}

/// Every piece of the timeline with its key and state, and the jobs that
/// render the ones in `[t - 2, t + ahead)` and their preparations, nearest
/// the playhead first. `submit` false only reports. `stage` is the width of
/// the picture on the screen: the preview is that big, or as big as this
/// machine keeps up with.
pub fn plan(p: &Project, t: f64, stage: u32, ahead: f64, submit: bool) -> Plan {
    let (w, fps) = engine().state().level().size(stage, p.width, p.fps);
    let (src, preps, pending) = sources(p, w <= PROXY_SIDE);
    let q = scaled(p, w, fps);
    let dur = p.duration().max(1.0 / p.fps.max(1) as f64);
    let tag = backend().label();
    let mut jobs: Vec<(String, f64, Job)> = Vec::new();
    let want = |a: f64, b: f64| b > t - VIDEO_PIECE && a < t + ahead;
    let prio = |a: f64| if a + VIDEO_PIECE > t { (a - t).max(0.0) } else { 5.0 + t - a };
    let overlaps = |a: f64, b: f64, pend: &[Pending]| {
        pend.iter().any(|x| x.ranges.iter().any(|(r0, r1)| *r0 < b && *r1 > a))
    };

    let mut video = Vec::new();
    let n = (dur / VIDEO_PIECE).ceil().max(1.0) as usize;
    for i in 0..n {
        let a = i as f64 * VIDEO_PIECE;
        let b = (a + VIDEO_PIECE).min(dur).max(a + 1.0 / p.fps.max(1) as f64);
        let comp = compose(&q, a, b, &src, true, false);
        let key = comp.fingerprint(&format!("pv1|{tag}|{fps}"));
        let out = dir("preview").join(format!("{key}.h264"));
        if want(a, b) && !out.is_file() {
            jobs.push((key.clone(), prio(a), Job::Piece(Piece::Video { comp, out, size: (q.width, q.height), fps, own: p.fps })));
        }
        video.push(PieceState { from: a, to: b, key, state: Ready::Idle, partial: overlaps(a, b, &pending) });
    }
    let mut audio = Vec::new();
    let n = (dur / AUDIO_PIECE).ceil().max(1.0) as usize;
    for i in 0..n {
        let a = i as f64 * AUDIO_PIECE;
        let b = (a + AUDIO_PIECE).min(dur).max(a + 0.05);
        let comp = compose(p, a, b, &src, false, true);
        let key = comp.fingerprint("pa1");
        let out = dir("preview").join(format!("{key}.wav"));
        if want(a, b) && !out.is_file() {
            // Sound runs ahead of the picture: it plays as a whole piece.
            jobs.push((key.clone(), prio(a) - 1.0, Job::Piece(Piece::Audio { comp, out, len: b - a })));
        }
        audio.push(PieceState { from: a, to: b, key, state: Ready::Idle, partial: overlaps(a, b, &pending) });
    }
    let slow: Vec<(String, f64, Job)> = preps
        .into_iter()
        .map(|(prep, at)| (prep.out().display().to_string(), (at - t).abs(), Job::Prep(prep)))
        .collect();

    let e = engine();
    let mut st = e.state();
    if submit {
        let keep: HashSet<&String> = jobs.iter().map(|(k, ..)| k).collect();
        st.fast.retain(|x| x.project != p.id || keep.contains(&x.key));
        for (key, prio, job) in jobs {
            if st.busy.contains(&key) || st.failed.contains_key(&key) {
                continue;
            }
            match st.fast.iter_mut().find(|x| x.key == key) {
                Some(x) => x.prio = prio,
                None => st.fast.push(Task { key, prio, project: p.id.clone(), job }),
            }
        }
        for (key, prio, job) in slow {
            if st.busy.contains(&key) || st.failed.contains_key(&key) {
                continue;
            }
            match st.slow.iter_mut().find(|x| x.key == key) {
                Some(x) => x.prio = x.prio.min(prio),
                None => st.slow.push(Task { key, prio, project: p.id.clone(), job }),
            }
        }
        e.start(&mut st);
        e.cv.notify_all();
    }
    let state_of = |key: &str, ready: bool| {
        if ready {
            Ready::Ready
        } else if st.busy.contains(key) {
            Ready::Busy
        } else if st.failed.contains_key(key) {
            Ready::Failed
        } else if st.fast.iter().any(|x| x.key == key) {
            Ready::Queued
        } else {
            Ready::Idle
        }
    };
    let mut error = None;
    for v in video.iter_mut() {
        v.state = state_of(&v.key, dir("preview").join(format!("{}.h264", v.key)).is_file());
        if v.state == Ready::Failed && error.is_none() {
            error = st.failed.get(&v.key).cloned();
        }
    }
    for v in audio.iter_mut() {
        v.state = state_of(&v.key, dir("preview").join(format!("{}.wav", v.key)).is_file());
        if v.state == Ready::Failed && error.is_none() {
            error = st.failed.get(&v.key).cloned();
        }
    }
    let preparing = st.slow.iter().filter(|x| x.project == p.id).count()
        + st.running_slow.iter().filter(|pid| **pid == p.id).count();
    Plan {
        width: q.width,
        height: q.height,
        fps,
        duration: dur,
        video,
        audio,
        pending,
        preparing,
        error,
    }
}

/// A rendered piece by its key (`.h264` or `.wav`), marked as used.
pub fn piece_file(key: &str, ext: &str) -> Option<PathBuf> {
    if key.len() != 32 || !key.bytes().all(|b| b.is_ascii_hexdigit()) || !matches!(ext, "h264" | "wav") {
        return None;
    }
    let f = dir("preview").join(format!("{key}.{ext}"));
    if !f.is_file() {
        return None;
    }
    touch(&f);
    Some(f)
}

fn touch(f: &Path) {
    if let Ok(h) = std::fs::File::options().append(true).open(f) {
        let _ = h.set_modified(std::time::SystemTime::now());
    }
}

/// One exact frame at `t` as JPEG, `w` wide. A draft reads proxies where
/// they exist; a full frame reads the originals.
pub fn frame(p: &Project, t: f64, w: u32, full: bool) -> Result<Vec<u8>> {
    let (src, ..) = sources(p, !full && w <= PROXY_SIDE);
    let q = scaled(p, w, p.fps);
    let fps = p.fps.max(1) as f64;
    let dur = p.duration();
    // Snap to the frame grid, inside the timeline.
    let t = ((t.clamp(0.0, (dur - 1.0 / fps).max(0.0)) * fps).floor()) / fps;
    let comp = compose(&q, t, t + 1.0 / fps, &src, true, false);
    let key = comp.fingerprint("frame1");
    let out = dir("frames").join(format!("{key}.jpg"));
    if out.is_file() {
        touch(&out);
        return Ok(std::fs::read(&out)?);
    }
    let work = Work::new("fr")?;
    atomic(&out, |tmp| {
        let mut c = comp.clone();
        c.script.push_str(";[vmain]format=yuvj420p[pf]");
        let script = c.materialize(&work.0)?;
        let mut a = c.input_args(&work.0);
        a.extend(
            [
                "-filter_complex_script",
                &script.display().to_string(),
                "-map",
                "[pf]",
                "-frames:v",
                "1",
                "-c:v",
                "mjpeg",
                "-q:v",
                if full { "2" } else { "4" },
                "-f",
                "image2",
                &tmp.display().to_string(),
            ]
            .map(String::from),
        );
        ffmpeg(&a)
    })?;
    swept();
    Ok(std::fs::read(&out)?)
}

/// Everything an export needs prepared (stabilized and denoised copies,
/// graphics), prepared now in order; `progress` gets 0..1 and answers
/// whether to go on. Returns the
/// sources for the export and the warnings.
pub fn prepare_for_export(p: &Project, progress: &mut dyn FnMut(f32) -> bool) -> Result<(Sources, Vec<String>)> {
    let (_, preps, _) = sources(p, false);
    let mut warnings = Vec::new();
    let shown = p.overlays.iter().filter(|o| !o.ghost).count();
    if shown > 0 && super::render::renderer().is_none() {
        warnings.push(format!(
            "{shown} graphics left out: they are drawn by the Lite browser (lite-browser), which is not installed"
        ));
    }
    // Graphics usually take most of the time (3D renders in software).
    let weight = |x: &Prep| match x {
        Prep::Graphic { o, .. } => o.dur.max(0.04) * 4.0,
        Prep::Stab { .. } => 4.0,
        _ => 1.0,
    };
    let total: f64 = preps.iter().map(|(x, _)| weight(x)).sum();
    let mut done = 0.0;
    for (x, _) in &preps {
        let share = weight(x) / total.max(1e-9);
        let base = done;
        match x {
            Prep::Graphic { p, o, .. } => {
                super::render::render_cached(p, o, &mut |f| progress((base + share * f as f64) as f32))?;
            }
            _ => run_prep(x)?,
        }
        done += share;
        if !progress(done as f32) {
            return Err(super::export::CANCELLED.into());
        }
    }
    let (src, ..) = sources(p, false);
    Ok((src, warnings))
}

/* ── workers ────────────────────────────────────────────────── */

#[derive(Clone, Debug)]
enum Job {
    Piece(Piece),
    Prep(Prep),
}

struct Task {
    key: String,
    prio: f64,
    project: String,
    job: Job,
}

#[derive(Default)]
struct State {
    fast: Vec<Task>,
    slow: Vec<Task>,
    busy: HashSet<String>,
    running_slow: Vec<String>,
    failed: HashMap<String, String>,
    started: bool,
    level: Option<Level>,
    /// Told when a piece or a preparation ends, or the size changes.
    changed: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Counts [`close`]: what it ended did not fail.
    epoch: u64,
}

impl State {
    fn level(&mut self) -> &mut Level {
        self.level.get_or_insert_with(|| Level::load(&dir("preview-level")))
    }
}

struct Engine {
    state: Mutex<State>,
    cv: Condvar,
}

fn engine() -> &'static Engine {
    static E: OnceLock<Engine> = OnceLock::new();
    E.get_or_init(|| Engine { state: Mutex::new(State::default()), cv: Condvar::new() })
}

impl Engine {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start(&'static self, st: &mut State) {
        if st.started {
            return;
        }
        st.started = true;
        for (i, slow) in [(0, false), (1, false), (2, true)] {
            let _ = std::thread::Builder::new()
                .name(format!("capture-preview-{i}"))
                .spawn(move || self.work(slow));
        }
    }

    fn work(&'static self, slow: bool) {
        super::in_preview();
        loop {
            let (task, epoch) = {
                let mut st = self.state();
                loop {
                    let q = if slow { &mut st.slow } else { &mut st.fast };
                    if let Some(i) = (0..q.len()).min_by(|a, b| q[*a].prio.total_cmp(&q[*b].prio)) {
                        let t = q.swap_remove(i);
                        st.busy.insert(t.key.clone());
                        if slow {
                            st.running_slow.push(t.project.clone());
                        }
                        break (t, st.epoch);
                    }
                    st = self.cv.wait(st).unwrap_or_else(PoisonError::into_inner);
                }
            };
            let t = Instant::now();
            let r = match &task.job {
                Job::Piece(x) => render_piece(x),
                Job::Prep(x) => run_prep(x),
            };
            let mut st = self.state();
            st.busy.remove(&task.key);
            if slow {
                if let Some(i) = st.running_slow.iter().position(|p| *p == task.project) {
                    st.running_slow.swap_remove(i);
                }
            }
            match r {
                Ok(()) => {
                    if let Job::Piece(Piece::Video { comp, size, fps, own, .. }) = &task.job {
                        if st.level().measured(t.elapsed().as_secs_f64(), comp.duration, size.0, *fps, *own) {
                            st.level().save(&dir("preview-level"));
                        }
                    }
                }
                Err(e) if st.epoch == epoch => {
                    eprintln!("lite-capture: preview: {e}");
                    st.failed.insert(task.key, e.to_string());
                }
                // Ended by `close`.
                Err(_) => {}
            }
            let tell = st.changed.clone();
            drop(st);
            if let Some(f) = tell {
                f();
            }
        }
    }
}

/// `f` is called from a worker whenever a plan may look different.
pub fn on_change(f: impl Fn() + Send + Sync + 'static) {
    engine().state().changed = Some(Arc::new(f));
}

/// The editor closed: nothing more is rendered, what renders now ends.
pub fn close() {
    let mut st = engine().state();
    st.fast.clear();
    st.slow.clear();
    st.changed = None;
    st.epoch += 1;
    drop(st);
    super::stop_running();
}

/// Forget failures (after the user changed something, a retry may work).
pub fn clear_failures() {
    engine().state().failed.clear();
}

/// Keep the preview and frame caches under `CACHE_CAP`, oldest use first.
/// Runs on every 40th write.
fn swept() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    if N.fetch_add(1, Ordering::Relaxed) % 40 != 39 {
        return;
    }
    sweep(CACHE_CAP);
}

pub fn sweep(cap: u64) {
    let mut files = Vec::new();
    for d in ["preview", "frames"] {
        let Ok(rd) = std::fs::read_dir(dir(d)) else { continue };
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    files.push((m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len(), e.path()));
                }
            }
        }
    }
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= cap {
        return;
    }
    files.sort();
    for (_, len, path) in files {
        if total <= cap * 4 / 5 {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_short() {
        let e = "[Parsed_eq_8 @ 0x7f43] Frame size or format changed without filter graph reinitialization\n[fc#0 @ 0x55] Error while filtering: Invalid argument\n";
        assert_eq!(short_error(e), "Frame size or format changed without filter graph reinitialization");
    }

    #[test]
    fn proxy_sizes_keep_the_shape() {
        assert_eq!(proxy_size(1920, 1080), Some((960, 540)));
        assert_eq!(proxy_size(2160, 3840), Some((540, 960)));
        assert_eq!(proxy_size(640, 360), None);
    }

    #[test]
    fn silence_is_a_valid_wav() {
        let w = silence(0.5);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(w.len(), 44 + 24000 * 4);
    }

    #[test]
    fn the_preview_canvas_keeps_the_project_shape() {
        let mut p = Project::default();
        p.width = 1920;
        p.height = 1080;
        let q = scaled(&p, 960, 15);
        assert_eq!((q.width, q.height, q.fps), (960, 540, 15));
        let q = scaled(&p, 4000, 999);
        assert_eq!((q.width, q.height, q.fps), (1920, 1080, p.fps));
    }
}
