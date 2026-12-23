//! Render a project to a file with one ffmpeg run.
//!
//! - Each clip is its own input, opened at its in-point (`-ss`/`-t` before
//!   `-i`): ffmpeg seeks to the nearest keyframe and decodes only what plays,
//!   instead of decoding the whole file and trimming it in a filter.
//! - Pictures are laid over a solid canvas in track order with `overlay`,
//!   each shifted to its timeline position with `setpts`, so the graph has no
//!   per-frame expressions.
//! - Rounded corners use the same anti-aliased mask as the live bubble,
//!   written once as a grey image and merged with `alphamerge`.
//! - HTML graphics come pre-rendered with alpha ([`super::render`]);
//!   captions are an ASS file drawn by libass.
//! - Audio clips are trimmed, re-timed (`atempo`), faded, delayed and mixed
//!   without normalisation, so levels stay what the user set.

use super::project::Project;
use crate::encoder::Backend;
use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    /// `mp4`, `gif` or `webm`.
    pub format: String,
    /// Output size; 0 keeps the project's.
    pub width: u32,
    pub height: u32,
    /// `contain` (bars) or `cover` (crop): how the canvas fits another shape.
    pub fit: String,
    /// Lower is better (CRF/QP).
    pub quality: u32,
    /// Only `[from, to)` of the timeline.
    pub from: Option<f64>,
    pub to: Option<f64>,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            format: "mp4".into(),
            width: 0,
            height: 0,
            fit: "cover".into(),
            quality: 20,
            from: None,
            to: None,
        }
    }
}

impl Preset {
    pub fn named(name: &str) -> Self {
        // Landscape sizes keep the whole picture (bars where the shapes
        // differ: a recorded window is rarely 16:9, and cropping it would
        // cut its edges and the captions at the bottom). Vertical and square
        // fill the frame, as Shorts, Reels and posts expect.
        let fit = |w, h| Preset {
            width: w,
            height: h,
            fit: "contain".into(),
            ..Preset::default()
        };
        let fill = |w, h| Preset {
            width: w,
            height: h,
            ..Preset::default()
        };
        match name {
            "1080p" => fit(1920, 1080),
            "720p" => fit(1280, 720),
            "4k" => fit(3840, 2160),
            "vertical" => fill(1080, 1920),
            "square" => fill(1080, 1080),
            "gif" => Preset {
                format: "gif".into(),
                width: 480,
                height: 0,
                fit: "contain".into(),
                ..Preset::default()
            },
            _ => Preset::default(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Job {
    pub project: String,
    /// `rendering`, `encoding`, `done`, `failed`.
    pub state: &'static str,
    pub progress: f32,
    pub output: Option<PathBuf>,
    pub error: Option<String>,
    /// What was left out (graphics without the renderer).
    pub warnings: Vec<String>,
}

/// Exports running in this process: it stays until they end.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

pub fn running() -> usize {
    RUNNING.load(Ordering::Acquire)
}

pub use super::compose::{captions_ass, esc_filter_path};
use super::compose::{compose, even, Comp, Sources};

pub struct Graph {
    pub args: Vec<String>,
    pub duration: f64,
}

/// Build the ffmpeg command for `p`. `overlays` maps an overlay id to its
/// pre-rendered alpha video. The picture and the sound come from
/// [`compose`] (the same graph the preview renders); only the output
/// stage is the export's own.
pub fn build(
    p: &Project,
    preset: &Preset,
    overlays: &HashMap<String, PathBuf>,
    work: &Path,
    out: &Path,
    backend: &Backend,
) -> Result<Graph> {
    let src = Sources { overlays: overlays.clone(), ..Sources::default() };
    build_with(p, preset, &src, work, out, backend)
}

pub fn build_with(
    p: &Project,
    preset: &Preset,
    src: &Sources,
    work: &Path,
    out: &Path,
    backend: &Backend,
) -> Result<Graph> {
    let from = preset.from.unwrap_or(0.0).max(0.0);
    let to = preset.to.unwrap_or_else(|| p.duration()).min(p.duration());
    let gif = preset.format == "gif";
    let comp = compose(p, from, to, src, true, !gif);
    output(&comp, p, preset, work, out, backend)
}

/// The export's output stage over a composition.
fn output(
    comp: &Comp,
    p: &Project,
    preset: &Preset,
    work: &Path,
    out: &Path,
    backend: &Backend,
) -> Result<Graph> {
    let total = comp.duration;
    let (cw, ch) = (p.width, p.height);
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostats", "-y"]
        .map(String::from)
        .to_vec();
    let (ow, oh) = match (preset.width, preset.height) {
        (0, 0) => (cw, ch),
        (w, 0) => (w & !1, even(w as f64 * ch as f64 / cw as f64)),
        (0, h) => (even(h as f64 * cw as f64 / ch as f64), h & !1),
        (w, h) => (w & !1, h & !1),
    };
    let (pre, pix, coder) = if preset.format == "mp4" {
        super::h264(backend, preset.quality.clamp(10, 40), "veryfast", (ow, oh, p.fps))
    } else {
        (Vec::new(), "format=yuv420p", Vec::new())
    };
    a.extend(pre);
    let fitf = if (ow, oh) == (cw, ch) {
        String::new()
    } else if preset.fit == "contain" {
        format!(",scale={ow}:{oh}:force_original_aspect_ratio=decrease,pad={ow}:{oh}:(ow-iw)/2:(oh-ih)/2:color={}", p.background.replace('#', "0x"))
    } else {
        format!(",scale={ow}:{oh}:force_original_aspect_ratio=increase,crop={ow}:{oh}")
    };
    let gif = preset.format == "gif";
    let mut comp = comp.clone();
    let vmain = comp.vout.clone().unwrap_or_else(|| "vmain".into());
    let mut f = String::new();
    if gif {
        let _ = write!(f, ";[{vmain}]fps=12{fitf},split[g1][g2];[g1]palettegen=stats_mode=diff[pal];[g2][pal]paletteuse=dither=bayer:bayer_scale=4[vout]");
    } else {
        let _ = write!(f, ";[{vmain}]null{fitf},{pix}[vout]");
    }
    comp.script.push_str(&f);
    let script = comp.materialize(work)?;
    a.extend(comp.input_args(work));
    a.extend([
        "-filter_complex_script".into(),
        script.display().to_string(),
        "-map".into(),
        "[vout]".into(),
    ]);
    if gif {
        a.extend(["-loop".into(), "0".into()]);
    } else {
        a.extend(["-map".into(), format!("[{}]", comp.aout.clone().unwrap_or_else(|| "amain".into()))]);
        if preset.format == "webm" {
            a.extend(["-c:v", "libvpx-vp9", "-row-mt", "1", "-deadline", "good", "-cpu-used", "4", "-b:v", "0"].map(String::from));
            a.extend(["-crf".into(), (preset.quality + 12).clamp(15, 50).to_string()]);
        } else {
            a.extend(coder);
        }
        if preset.format == "webm" {
            a.extend(["-c:a", "libopus", "-b:a", "160k"].map(String::from));
        } else {
            a.extend(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"].map(String::from));
        }
        a.extend(["-r".into(), p.fps.to_string()]);
    }
    a.extend([
        "-t".into(),
        format!("{total:.3}"),
        out.display().to_string(),
    ]);
    Ok(Graph {
        args: a,
        duration: total,
    })
}

/// An export of this process: its window reads [`Export::job`].
pub struct Export {
    job: Arc<Mutex<Job>>,
    cancel: Arc<AtomicBool>,
}

impl Export {
    pub fn job(&self) -> Job {
        self.job.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// What a running export says about itself.
struct Report<'a> {
    job: &'a Mutex<Job>,
    cancel: &'a AtomicBool,
    changed: &'a (dyn Fn() + 'a),
    /// The percent last told.
    told: i32,
}

impl Report<'_> {
    fn set(&mut self, f: impl FnOnce(&mut Job)) {
        let mut j = self.job.lock().unwrap_or_else(PoisonError::into_inner);
        let was = j.state;
        f(&mut j);
        let (now, percent) = (j.state, (j.progress * 100.0) as i32);
        drop(j);
        if percent != self.told || now != was {
            self.told = percent;
            (self.changed)();
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

/// Starts an export in the background; `changed` is called whenever its
/// percentage or state does.
pub fn start(home: PathBuf, p: Project, preset: Preset, changed: impl Fn() + Send + 'static) -> Export {
    let job = Arc::new(Mutex::new(Job { project: p.id.clone(), state: "rendering", ..Job::default() }));
    let cancel = Arc::new(AtomicBool::new(false));
    let e = Export { job: job.clone(), cancel: cancel.clone() };
    RUNNING.fetch_add(1, Ordering::AcqRel);
    let spawned = std::thread::Builder::new().name("capture-export".into()).spawn(move || {
        let mut told = Report { job: &job, cancel: &cancel, changed: &changed, told: -1 };
        let r = run(&home, &p, &preset, &mut told);
        RUNNING.fetch_sub(1, Ordering::AcqRel);
        told.set(|j| match r {
            Ok(out) => {
                j.state = "done";
                j.progress = 1.0;
                j.output = Some(out);
            }
            Err(e) => {
                j.state = "failed";
                j.error = Some(e.to_string());
            }
        });
    });
    if spawned.is_err() {
        RUNNING.fetch_sub(1, Ordering::AcqRel);
        e.job.lock().unwrap_or_else(PoisonError::into_inner).state = "failed";
    }
    e
}

fn run(home: &Path, p: &Project, preset: &Preset, told: &mut Report) -> Result<PathBuf> {
    let work = super::Work::new("export")?;
    // Graphics, stabilized and denoised copies first (cached, shared with the
    // preview): they move the first 60 % when there are any.
    let mut prepared = false;
    let (src, warnings) = super::preview::prepare_for_export(p, &mut |f| {
        prepared = true;
        told.set(|j| j.progress = 0.6 * f);
        !told.cancelled()
    })?;
    let base = if prepared { 0.6 } else { 0.0 };
    told.set(|j| {
        j.warnings = warnings;
        j.state = "encoding";
    });
    let dir = crate::library::capture_dir(home).join("Exports");
    std::fs::create_dir_all(&dir)?;
    let ext = match preset.format.as_str() {
        "gif" => "gif",
        "webm" => "webm",
        _ => "mp4",
    };
    let name: String = p.title.chars().map(|c| if c == '/' || c.is_control() { '-' } else { c }).collect();
    // A title of dots would hide the file or leave the folder.
    let out = unique(&dir.join(format!("{} {}.{ext}", name.trim().trim_start_matches('.'), stamp())));
    // Hidden until whole, so a reader never sees half a file.
    let part = dir.join(format!(".{}.{ext}", uuid::Uuid::new_v4().simple()));
    let done = encode(p, preset, &src, &work.0, &part, super::backend(), base, told);
    match done {
        Ok(()) => {
            std::fs::rename(&part, &out)?;
            Ok(out)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn encode(p: &Project, preset: &Preset, src: &Sources, work: &Path, out: &Path, backend: &Backend, base: f32, told: &mut Report) -> Result<()> {
    use std::io::{BufRead, Read};
    use std::process::{Command, Stdio};
    let g = build_with(p, preset, src, work, out, backend)?;
    let mut child = Command::new("ffmpeg").args(["-progress", "pipe:1"]).args(&g.args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let err = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = e.read_to_string(&mut s);
            s
        })
    });
    if let Some(o) = child.stdout.take() {
        for line in std::io::BufReader::new(o).lines().map_while(|l| l.ok()) {
            if told.cancelled() {
                let _ = child.kill();
                break;
            }
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                let frac = (us / 1e6 / g.duration).clamp(0.0, 1.0) as f32;
                told.set(|j| j.progress = base + (1.0 - base) * frac * 0.99);
            }
        }
    }
    let ok = child.wait()?.success();
    let err = err.and_then(|t| t.join().ok()).unwrap_or_default();
    if told.cancelled() {
        return Err(CANCELLED.into());
    }
    if !ok {
        return Err(super::preview::short_error(&err).into());
    }
    Ok(())
}

/// The error of an export the user stopped.
pub const CANCELLED: &str = "cancelled";

fn stamp() -> String {
    let t = (super::project::now_ms() / 1000) as libc::time_t;
    // SAFETY: localtime_r fills `tm`.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    format!(
        "{:04}-{:02}-{:02} {:02}.{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min
    )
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
    (2..)
        .map(|i| p.with_file_name(format!("{stem} ({i}).{ext}")))
        .find(|c| !c.exists())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::project::{apply, Media};
    use serde_json::json;

    fn proj() -> Project {
        let mut p = Project::default();
        p.media.push(Media {
            id: "m1".into(),
            path: "/v/a.mp4".into(),
            info: crate::editor::media::Info {
                kind: "video".into(),
                duration: 20.0,
                width: 1920,
                height: 1080,
                fps: 30.0,
                audio_tracks: 1,
                has_video: true,
            },
            ..Media::default()
        });
        p
    }

    #[test]
    fn clips_seek_at_the_input_and_mix_audio() {
        let mut p = proj();
        apply(&mut p, &json!({"op": "add_clip", "media": "m1", "track": "v1", "at": 2, "in": 5, "out": 9, "speed": 2})).unwrap();
        apply(
            &mut p,
            &json!({"op": "add_clip", "media": "m1", "track": "a1", "at": 0, "in": 0, "out": 3}),
        )
        .unwrap();
        let dir = std::env::temp_dir();
        let g = build(
            &p,
            &Preset::default(),
            &HashMap::new(),
            &dir,
            Path::new("/o.mp4"),
            &Backend::X264 { preset: "x".into() },
        )
        .unwrap();
        let a = g.args.join(" ");
        assert!(a.contains("-ss 5.000 -t 4.000 -i /v/a.mp4"));
        assert!((g.duration - 4.0).abs() < 1e-9);
        let graph = std::fs::read_to_string(dir.join("graph.txt")).unwrap();
        assert!(graph.contains("setpts=PTS/2.000000"));
        assert!(graph.contains("setpts=PTS+2.000/TB"));
        assert!(graph.contains("amix=inputs=2:normalize=0"));
        assert!(graph.contains("atempo=2.000000"));
    }

    #[test]
    fn atempo_chains_for_slow_motion() {
        use crate::editor::compose::atempo;
        assert_eq!(atempo(0.25), "atempo=0.5,atempo=0.500000");
        assert_eq!(atempo(1.0), "");
    }

    #[test]
    fn ass_times() {
        assert_eq!(crate::editor::compose::ass_time(3661.25), "1:01:01.25");
    }
}
