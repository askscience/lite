//! The mixer: turns an [`Arrangement`] into per-track stems, shared returns
//! and a mastered stereo mix.
//!
//! ```text
//!  clips ─► track buffer ─► track inserts ─► [stem] ─► fader/pan (automated) ─┬─► master sum
//!                                                                             ├─► reverb send ─► reverb return ─┤
//!                                                                             └─► delay send  ─► delay return  ─┘
//!  master sum ─► master inserts ─► bus (gain/drive/width) ─► glue ─► look-ahead limiter ─► loudness trim
//! ```
//!
//! * Stems (everything before the fader) are cached by a hash of what made
//!   them, so editing one track re-renders only that track; the browser plays
//!   the stems through its own faders for a live mixer.
//! * The fader and pan laws match the Web Audio nodes the window uses
//!   (`GainNode` + `StereoPannerNode`), so monitoring and export agree.
//! * The limiter's look-ahead is compensated (the output is not delayed) and
//!   loudness normalisation is applied *before* the limiter, then re-measured,
//!   so a −14 LUFS target never hard-clips.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;

use crate::audio::AudioResolver;
use crate::clip::{clip_seed, AudioPlayer};
use crate::dsp::limiter::Limiter;
use crate::dsp::loudness;
use crate::dsp::util::db_to_gain;
use crate::dsp::BLOCK;
use crate::engine::{render_pattern_clip, Arrangement, ArrangementClip, ArrangementTrack, AutomationLane, PlanarRender, TrackSends, BUS, MAX_CLIPS, MAX_TRACKS};
use crate::live::{Mixer, MixerSpec};
use crate::strip::{fx_val, Bay, Buses, Chain, Fader, Master, Returns};

/// Seconds rendered past the arrangement end for releases and return tails.
const END_TAIL_SECS: f64 = 4.0;

/// What a render should produce.
#[derive(Debug, Clone, Copy)]
pub struct MixOptions {
    /// Keep the per-track stems and returns in the result.
    pub stems: bool,
    /// Apply the `fx.loudness` target.
    pub normalize: bool,
}

impl MixOptions {
    pub fn export() -> Self {
        Self { stems: false, normalize: true }
    }

    pub fn monitor() -> Self {
        Self { stems: true, normalize: true }
    }
}

/// One track's pre-fader audio.
pub struct Stem {
    pub l: Vec<f32>,
    pub r: Vec<f32>,
    pub sample_rate: u32,
    /// Frames it comes late, by its plug-ins: it is that much longer.
    pub late: u32,
}

impl Stem {
    pub fn peak(&self) -> f32 {
        self.l.iter().chain(self.r.iter()).fold(0.0f32, |m, x| m.max(x.abs()))
    }
}

/// A stem produced by a render, with its cache key.
pub struct TrackStem {
    pub track_id: String,
    pub key: String,
    pub stem: Arc<Stem>,
    /// Post-fader loudness/peak of the track (for the AI's mix analysis).
    pub lufs: f64,
    pub peak: f32,
}

pub struct MixResult {
    pub sample_rate: u32,
    pub frames: usize,
    pub master: PlanarRender,
    /// Loudness of the mix before the loudness trim, and the trim applied.
    pub pre_lufs: f64,
    pub trim_db: f64,
    pub tracks: Vec<TrackStem>,
    pub reverb: Option<(String, Arc<Stem>)>,
    pub delay: Option<(String, Arc<Stem>)>,
}

/* ── Stem cache ─────────────────────────────────────────────── */

struct StemCache {
    map: HashMap<String, (Arc<Stem>, u64)>,
    tick: u64,
    frames: usize,
}

fn stem_cache() -> &'static Mutex<StemCache> {
    static C: OnceLock<Mutex<StemCache>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(StemCache { map: HashMap::new(), tick: 0, frames: 0 }))
}

/// A cached stem by key (the `GET /api/studio/mix/stem/:key` route).
pub fn cached_stem(key: &str) -> Option<Arc<Stem>> {
    let mut c = stem_cache().lock().ok()?;
    c.tick += 1;
    let t = c.tick;
    c.map.get_mut(key).map(|e| {
        e.1 = t;
        e.0.clone()
    })
}

fn put_stem(key: &str, stem: Arc<Stem>) {
    let Ok(mut c) = stem_cache().lock() else { return };
    c.tick += 1;
    let t = c.tick;
    let size = stem.l.len();
    if let Some(old) = c.map.insert(key.to_string(), (stem, t)) {
        c.frames -= old.0.l.len();
    }
    c.frames += size;
    while c.frames as u64 > CACHE_FRAMES.load(Ordering::Relaxed) && c.map.len() > 1 {
        let Some(oldest) = c.map.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| k.clone()) else { break };
        if let Some(v) = c.map.remove(&oldest) {
            c.frames -= v.0.l.len();
        }
    }
}

fn hash_key(parts: &[&str]) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in parts {
        p.hash(&mut h);
    }
    // Two independent hashes → 128-bit key; collisions are not a concern.
    let a = h.finish();
    let mut h2 = std::collections::hash_map::DefaultHasher::new();
    a.hash(&mut h2);
    for p in parts.iter().rev() {
        p.hash(&mut h2);
    }
    format!("{:016x}{:016x}", a, h2.finish())
}

/* ── Sends ──────────────────────────────────────────────────── */

/// Effective sends: explicit, else derived from the clips' pattern fx (and
/// the arrangement's legacy global `reverb_mix`/`delay_mix`).
pub fn effective_sends(a: &Arrangement, t: &ArrangementTrack) -> TrackSends {
    if let Some(s) = t.sends {
        return TrackSends { reverb: s.reverb.clamp(0.0, 1.0), delay: s.delay.clamp(0.0, 1.0) };
    }
    if t.kind == BUS {
        return TrackSends::default();
    }
    let mut s = TrackSends::default();
    for c in a.clips.iter().filter(|c| c.track == t.id && c.audio.is_none()) {
        s.reverb = s.reverb.max(c.pattern.fx.get("reverb_mix").copied().unwrap_or(0.0));
        s.delay = s.delay.max(c.pattern.fx.get("delay_mix").copied().unwrap_or(0.0));
    }
    s.reverb = s.reverb.max(a.fx.get("reverb_mix").copied().unwrap_or(0.0)).clamp(0.0, 1.0);
    s.delay = s.delay.max(a.fx.get("delay_mix").copied().unwrap_or(0.0)).clamp(0.0, 1.0);
    s
}

/* ── Track rendering ────────────────────────────────────────── */

/// Where clips rendered ahead for playback are found: a render takes them
/// from there instead of making them again. They are the same samples.
static RECORDED: OnceLock<crate::stem::Store> = OnceLock::new();

pub fn use_recordings(dir: std::path::PathBuf) {
    let _ = RECORDED.set(crate::stem::Store::new(dir, None));
}

/// Render every clip of one track into a buffer of `total` frames, then run
/// the track inserts (not when `dry`: the desk runs them). Pure function of its inputs (cached by the caller).
fn render_track_stem(
    a: &Arrangement,
    t: &ArrangementTrack,
    clips: &[(usize, &ArrangementClip)],
    resolver: &dyn AudioResolver,
    sr: f64,
    total: usize,
    dry: bool,
) -> Result<Stem, String> {
    let bpm = a.bpm;
    let spb = sr * 60.0 / bpm;
    let mut l = vec![0.0f32; total];
    let mut r = vec![0.0f32; total];
    for (_, clip) in clips {
        let offset = (clip.start * spb).round() as usize;
        if offset >= total {
            continue;
        }
        let gain = db_to_gain(clip.gain_db);
        if let Some(audio) = &clip.audio {
            let d = crate::audio::clip(&resolver.resolve(&audio.src)?, audio, bpm, sr as u32)?;
            let p = AudioPlayer::new(d, audio, clip.length_beats, spb, sr, total - offset);
            p.render(0, gain, &mut l[offset..], &mut r[offset..]);
        } else {
            let kept = RECORDED.get().and_then(|s| {
                let r = crate::stem::ClipRecipe::of_clip(clip, &t.automation.lanes, bpm, clip_seed(&t.id), sr)?;
                s.get(crate::stem::Recipe::Clip(r).key()).filter(|s| s.is_done())
            });
            if let Some(s) = kept {
                s.read(0, gain, 0.0, &mut l[offset..], &mut r[offset..], &mut 0);
                continue;
            }
            let beats = clip.length_beats.unwrap_or_else(|| crate::engine::pattern_beats(&clip.pattern));
            let (cl, cr) = render_pattern_clip(&clip.pattern, bpm, clip.start, beats, clip.looped, clip.offset_beats, &t.automation.lanes, clip_seed(&t.id), sr)?;
            let n = cl.len().min(total - offset);
            for i in 0..n {
                l[offset + i] += cl[i] * gain;
                r[offset + i] += cr[i] * gain;
            }
        }
    }

    if let Some(s) = RECORDED.get() {
        s.close_unused();
    }

    // Track inserts, with `fx.<j>.<key>` automation at control rate.
    let mut chain = Chain::new(if dry { &[] } else { &t.fx }, &t.automation.lanes, sr)?.at(a.bpm).written();
    let late = chain.latency();
    if !chain.is_empty() {
        l.resize(total + late as usize, 0.0);
        r.resize(total + late as usize, 0.0);
        for (b, (bl, br)) in l.chunks_mut(BLOCK).zip(r.chunks_mut(BLOCK)).enumerate() {
            chain.process((b * BLOCK) as f64 / spb, bl, br);
        }
    }
    Ok(Stem { l, r, sample_rate: sr as u32, late })
}

/// The cache key of a track's stem: everything that shapes the pre-fader
/// audio (the track minus its fader/pan/mute/solo/sends, its clips, tempo,
/// rate, length and the audio files' identity).
fn stem_key(a: &Arrangement, t: &ArrangementTrack, clips: &[(usize, &ArrangementClip)], resolver: &dyn AudioResolver, sr: f64, total: usize) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!("v3|{}|{}|{}", a.bpm, sr, total));
    parts.push(serde_json::to_string(&t.fx).unwrap_or_default());
    let lanes: Vec<&AutomationLane> = t
        .automation
        .lanes
        .iter()
        .filter(|l| l.param.starts_with("voice.") || l.param.starts_with("fx."))
        .collect();
    parts.push(serde_json::to_string(&lanes).unwrap_or_default());
    parts.push(t.id.clone());
    for (_, c) in clips {
        parts.push(serde_json::to_string(c).unwrap_or_default());
        if let Some(audio) = &c.audio {
            if let Ok(p) = resolver.resolve(&audio.src) {
                if let Ok(m) = std::fs::metadata(&p) {
                    parts.push(format!("{}|{}|{:?}", p.display(), m.len(), m.modified().ok()));
                }
            }
        }
    }
    let refs: Vec<&str> = parts.iter().map(|s| s.as_str()).collect();
    hash_key(&refs)
}

/// The desk after the stems, block by block: faders, sends, returns and the
/// master up to the limiter. What [`crate::live`] does with clips in place
/// of stems.
struct Desk {
    /// With the inserts of the buses and of tracks that listen to others: the
    /// other tracks' are in their stems.
    faders: Vec<(usize, Fader, Option<Chain>)>,
    bay: Bay,
    returns: Returns,
    master: Master,
}

/* ── Master ─────────────────────────────────────────────────── */

/// Run the look-ahead limiter over `pre × gain`, latency-compensated.
fn limit(pre_l: &[f32], pre_r: &[f32], gain: f32, ceiling_db: f64, sr: f64) -> (Vec<f32>, Vec<f32>) {
    let mut lim = Limiter::new(ceiling_db, 80.0, sr);
    let lat = lim.latency_frames();
    let n = pre_l.len();
    let mut l = Vec::with_capacity(n);
    let mut r = Vec::with_capacity(n);
    for i in 0..n + lat {
        let (x, y) = if i < n { (pre_l[i] * gain, pre_r[i] * gain) } else { (0.0, 0.0) };
        let (a, b) = lim.tick(x, y);
        if i >= lat {
            l.push(a);
            r.push(b);
        }
    }
    (l, r)
}

/* ── Entry point ────────────────────────────────────────────── */

/// Render an arrangement: stems (cached), returns, master.
/// Rough upper bound of the buffers one render holds at once (bytes): 3 GB,
/// or less on a small machine ([`set_memory`]).
static MEMORY: AtomicU64 = AtomicU64::new(3_000_000_000);
static CACHE_FRAMES: AtomicU64 = AtomicU64::new(40_000_000);

fn memory_budget() -> f64 {
    MEMORY.load(Ordering::Relaxed) as f64
}

/// What renders may use: `bytes` at once, a tenth of it kept as cached stems.
pub fn set_memory(bytes: u64) {
    MEMORY.store(bytes.min(3_000_000_000), Ordering::Relaxed);
    CACHE_FRAMES.store((bytes / 80).min(40_000_000), Ordering::Relaxed);
}

/// The master of an arrangement in one pass, with no stems: three buffers of
/// its length instead of three per track.
fn render_streaming(a: &Arrangement, resolver: &dyn AudioResolver, opts: &MixOptions, total: usize, spb: f64, sr: f64) -> Result<MixResult, String> {
    let mut mixer = Mixer::new(&MixerSpec { arr: a, sr, beat: 0.0, preroll: 0.0, looped: false, live: false, slots: None, stems: None, tracks: None, resolver })?;
    let mut master = Master::new(a, sr)?.written();
    let late = mixer.late() + master.chain_latency();
    let (mut l, mut r) = mixer.render_offline(total + late);
    for (b, (bl, br)) in l.chunks_mut(BLOCK).zip(r.chunks_mut(BLOCK)).enumerate() {
        master.pre((b * BLOCK) as u64, bl, br);
    }
    l.drain(..late);
    r.drain(..late);
    let f = finish(a, opts, l, r, spb, sr);
    Ok(MixResult { sample_rate: sr as u32, frames: total, master: f.master, pre_lufs: f.pre_lufs, trim_db: f.trim_db, tracks: Vec::new(), reverb: None, delay: None })
}

/// One render at a time per process: the window re-renders on every edit,
/// and parallel renders of a long project multiply its memory (each holds
/// every stem plus the master buffers). Queued callers wait their turn.
fn render_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let m = LOCK.get_or_init(|| Mutex::new(()));
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Block until no render is running (the guard is dropped by the caller
/// right away; `render_mix` takes the lock itself).
pub fn wait_idle() -> std::sync::MutexGuard<'static, ()> {
    render_lock()
}

pub fn render_mix(a: &Arrangement, resolver: &dyn AudioResolver, opts: &MixOptions) -> Result<MixResult, String> {
    let a = &*crate::mods::resolved(a);
    let _guard = render_lock();
    crate::dsp::util::denormals_off();
    let t0 = std::time::Instant::now();
    let trace = std::env::var_os("STUDIO_TRACE").is_some();
    let tr = |what: &str| if trace { eprintln!("[mix] {what}: {:.3}s", t0.elapsed().as_secs_f64()) };
    if a.tracks.is_empty() {
        return Err("arrangement needs at least one track".into());
    }
    if a.tracks.len() > MAX_TRACKS {
        return Err(format!("too many tracks (max {MAX_TRACKS})"));
    }
    if a.clips.len() > MAX_CLIPS {
        return Err(format!("too many clips (max {MAX_CLIPS})"));
    }
    for c in &a.clips {
        if !a.tracks.iter().any(|t| t.id == c.track) {
            return Err(format!("clip references unknown track `{}`", c.track));
        }
    }
    let sr = crate::engine::arrangement_sr(a);
    let bpm = a.bpm.clamp(40.0, 240.0);
    let spb = sr * 60.0 / bpm;
    // Long enough for the arrangement, every clip's natural end and a tail.
    let mut end_beats = a.length_beats;
    for c in &a.clips {
        let len = c.length_beats.unwrap_or_else(|| if c.audio.is_some() { 0.0 } else { crate::engine::pattern_beats(&c.pattern) });
        end_beats = end_beats.max(c.start + len);
    }
    let total = (end_beats * spb).ceil() as usize + (END_TAIL_SECS * sr) as usize;
    // stems (2 per track) + sum/returns/post/limiter buffers (~12), f32.
    let estimate = total as f64 * (a.tracks.len() as f64 * 2.0 + 12.0) * 4.0;
    if !opts.stems && estimate > memory_budget() {
        // Too long for this machine to hold every track at once: the same
        // parts, run together the way they are heard.
        return render_streaming(a, resolver, opts, total, spb, sr);
    }
    if estimate > memory_budget() {
        return Err(format!(
            "the project is too long to render ({:.0} s × {} tracks needs ≈ {:.1} GB) — shorten it or render fewer tracks",
            total as f64 / sr,
            a.tracks.len(),
            estimate / 1e9
        ));
    }
    let bay = Bay::new(a);
    let open = crate::route::Routes::of(a).open(a);
    // Tracks whose effects need the others, or what the strip hears.
    let dry: Vec<bool> = a.tracks.iter().enumerate().map(|(i, t)| bay.hears(i) || crate::mods::listens(t)).collect();
    let runs: Vec<bool> = open.iter().enumerate().map(|(i, on)| *on || bay.is_heard(i)).collect();

    // Stems: from the cache, else rendered in parallel.
    struct Job<'a> {
        track: &'a ArrangementTrack,
        clips: Vec<(usize, &'a ArrangementClip)>,
        key: String,
        stem: Option<Arc<Stem>>,
    }
    let mut jobs: Vec<Job> = a
        .tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let clips: Vec<(usize, &ArrangementClip)> = a.clips.iter().enumerate().filter(|(_, c)| c.track == t.id).collect();
            let mut key = stem_key(a, t, &clips, resolver, sr, total);
            if dry[i] {
                key.push_str("-dry");
            }
            // A bus has no sound of its own.
            let stem = if t.kind == BUS { Some(Arc::new(Stem { l: Vec::new(), r: Vec::new(), sample_rate: sr as u32, late: 0 })) } else { cached_stem(&key) };
            Job { track: t, clips, key, stem }
        })
        .collect();
    let needed: Vec<usize> = jobs
        .iter()
        .enumerate()
        .filter(|(i, j)| j.stem.is_none() && (opts.stems || runs[*i]))
        .map(|(i, _)| i)
        .collect();
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 4);
    let mut results: Vec<(usize, Result<Stem, String>)> = Vec::new();
    if needed.len() <= 1 || workers == 1 {
        for &i in &needed {
            results.push((i, render_track_stem(a, jobs[i].track, &jobs[i].clips, resolver, sr, total, dry[i])));
        }
    } else {
        let chunk = needed.len().div_ceil(workers);
        let (jobs_ref, dry_ref) = (&jobs, &dry);
        std::thread::scope(|scope| {
            let handles: Vec<_> = needed
                .chunks(chunk)
                .map(|ids| {
                    scope.spawn(move || {
                        crate::dsp::util::denormals_off();
                        ids.iter()
                            .map(|&i| (i, render_track_stem(a, jobs_ref[i].track, &jobs_ref[i].clips, resolver, sr, total, dry_ref[i])))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            for h in handles {
                match h.join() {
                    Ok(v) => results.extend(v),
                    Err(_) => results.push((usize::MAX, Err("a track render panicked".into()))),
                }
            }
        });
    }
    for (i, res) in results {
        if i == usize::MAX {
            return Err(res.err().unwrap_or_default());
        }
        let stem = Arc::new(res.map_err(|e| format!("track `{}`: {e}", jobs[i].track.name))?);
        put_stem(&jobs[i].key, stem.clone());
        jobs[i].stem = Some(stem);
    }

    tr("stems");
    // Faders, sends, returns, the master up to the limiter.
    let mut desk = Desk {
        faders: Vec::with_capacity(jobs.len()),
        bay,
        returns: Returns::new(a, sr),
        master: Master::new(a, sr)?.written(),
    };
    for i in desk.bay.order().iter().copied().filter(|i| runs[*i] && jobs[*i].stem.is_some()) {
        let t = jobs[i].track;
        let mut f = Fader::new(t, effective_sends(a, t), open[i], 0.0, spb, sr);
        f.mixed = desk.bay.is_mixed(i);
        let chain = if t.kind == BUS || dry[i] { Some(Chain::of(t, sr)?.at(a.bpm).written()) } else { None };
        desk.faders.push((i, f, chain));
    }
    for (_, f, _) in desk.faders.iter().filter(|(i, ..)| open[*i]) {
        let (rl, dl) = f.lanes.feeds();
        desk.returns.reverb_on |= f.sends.reverb > 0.0 || rl;
        desk.returns.delay_on |= f.sends.delay > 0.0 || dl;
    }
    // Plug-ins that come late: the rest waits, and what was waited for is cut
    // off at the end.
    let mut own = vec![0u32; jobs.len()];
    for (i, _, chain) in &desk.faders {
        own[*i] = jobs[*i].stem.as_ref().map_or(0, |s| s.late) + chain.as_ref().map_or(0, |c| c.latency());
    }
    desk.bay.plan(|i| own[i]);
    let song = total;
    let mix_late = desk.bay.late();
    let late = mix_late + desk.master.chain_latency();
    let total = total + late;
    let mut sum_l = vec![0.0f32; total];
    let mut sum_r = vec![0.0f32; total];
    // Post-fader signals (for the loudness of each track) and the returns.
    let mut post: Vec<Option<[Vec<f32>; 2]>> = jobs.iter().map(|_| None).collect();
    let mut rets: Option<[Vec<f32>; 4]> = opts.stems.then(|| {
        let on = [desk.returns.reverb_on, desk.returns.reverb_on, desk.returns.delay_on, desk.returns.delay_on];
        on.map(|on| vec![0.0f32; if on { total } else { 0 }])
    });
    if opts.stems {
        for (i, ..) in desk.faders.iter().filter(|(i, ..)| open[*i]) {
            post[*i] = Some([vec![0.0; total], vec![0.0; total]]);
        }
    }
    let mut buses = Buses::default();
    let mut stem = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
    let mut none = [[0.0f32; BLOCK]; 4];
    let mut pos = 0;
    while pos < total {
        let n = BLOCK.min(total - pos);
        buses.clear(n);
        desk.bay.clear(n);
        for (i, f, chain) in &mut desk.faders {
            let Some(s) = &jobs[*i].stem else { continue };
            let (sl, sr) = (&mut stem.0[..n], &mut stem.1[..n]);
            if s.l.is_empty() {
                sl.fill(0.0);
                sr.fill(0.0);
                desk.bay.take(*i, sl, sr);
            } else {
                let m = s.l.len().saturating_sub(pos).min(n);
                sl[m..].fill(0.0);
                sr[m..].fill(0.0);
                sl[..m].copy_from_slice(&s.l[pos.min(s.l.len())..][..m]);
                sr[..m].copy_from_slice(&s.r[pos.min(s.r.len())..][..m]);
            }
            if let Some(chain) = chain {
                chain.process_in(&desk.bay, *i, pos as f64 / spb, sl, sr);
            }
            desk.bay.tap(*i, sl, sr);
            if !open[*i] {
                continue;
            }
            f.ready(pos as f64 / spb, chain.as_ref().map_or(&[0.0; crate::mods::MAX_MODS], |c| c.heard()), &mut desk.bay, *i);
            desk.bay.give(*i, true, sl, sr);
            desk.bay.mix(*i, f, pos as u64, sl, sr, &mut buses);
            desk.bay.give(*i, false, sl, sr);
            if let Some(p) = &mut post[*i] {
                p[0][pos..pos + n].copy_from_slice(&stem.0[..n]);
                p[1][pos..pos + n].copy_from_slice(&stem.1[..n]);
            }
        }
        let mut k = 0;
        let [n0, n1, n2, n3] = &mut none;
        let spare = [n0, n1, n2, n3];
        let mut spare = spare.map(|s| &mut s[..n]);
        if let Some(r) = &mut rets {
            for v in r.iter_mut() {
                if !v.is_empty() {
                    // The return's own signal goes straight to its stem.
                    spare[k] = &mut v[pos..pos + n];
                }
                k += 1;
            }
        }
        desk.returns.process(n, &mut buses, Some(&mut spare));
        let (ol, or) = (&mut sum_l[pos..pos + n], &mut sum_r[pos..pos + n]);
        ol.copy_from_slice(&buses.sum[0][..n]);
        or.copy_from_slice(&buses.sum[1][..n]);
        desk.master.pre(pos as u64, ol, or);
        pos += n;
    }
    if late > 0 {
        let cut = |v: &mut Vec<f32>, by: usize| {
            if !v.is_empty() {
                v.drain(..by);
                v.truncate(song);
            }
        };
        cut(&mut sum_l, late);
        cut(&mut sum_r, late);
        for (i, p) in post.iter_mut().enumerate() {
            p.iter_mut().flatten().for_each(|v| cut(v, desk.bay.late_of(i)));
        }
        rets.iter_mut().flatten().for_each(|v| cut(v, mix_late));
    }
    let total = song;
    let mut stems_out = Vec::new();
    if opts.stems {
        for (j, p) in jobs.iter().zip(&post) {
            let Some(stem) = &j.stem else { continue };
            let (lufs, peak) = match p {
                Some(p) => {
                    let rep = loudness::measure(&[&p[0][..], &p[1][..]], sr);
                    (rep.integrated_lufs, rep.peak)
                }
                None => (-70.0, 0.0),
            };
            stems_out.push(TrackStem { track_id: j.track.id.clone(), key: j.key.clone(), stem: stem.clone(), lufs, peak });
        }
    }
    drop(post);
    let (mut reverb_stem, mut delay_stem) = (None, None);
    if let Some([rl, rr, dl, dr]) = rets {
        let stem = |l: Vec<f32>, r: Vec<f32>| l.iter().chain(&r).any(|x| *x != 0.0).then(|| Arc::new(Stem { l, r, sample_rate: sr as u32, late: 0 }));
        reverb_stem = stem(rl, rr);
        delay_stem = stem(dl, dr);
    }
    tr("desk");
    let f = finish(a, opts, sum_l, sum_r, spb, sr);
    let rkey = |name: &str| hash_key(&[name, &f.master.frames.to_string(), &jobs.iter().map(|j| j.key.as_str()).collect::<Vec<_>>().join(",")]);
    let reverb = reverb_stem.map(|s| {
        let k = format!("rv{}", &rkey("reverb")[2..]);
        put_stem(&k, s.clone());
        (k, s)
    });
    let delay = delay_stem.map(|s| {
        let k = format!("dl{}", &rkey("delay")[2..]);
        put_stem(&k, s.clone());
        (k, s)
    });
    Ok(MixResult { sample_rate: sr as u32, frames: total, master: f.master, pre_lufs: f.pre_lufs, trim_db: f.trim_db, tracks: stems_out, reverb, delay })
}

struct Finished {
    master: PlanarRender,
    pre_lufs: f64,
    trim_db: f64,
}

/// The last stage: limiter, loudness target, trailing silence.
fn finish(a: &Arrangement, opts: &MixOptions, sum_l: Vec<f32>, sum_r: Vec<f32>, spb: f64, sr: f64) -> Finished {
    let ceiling = fx_val(&a.fx, "ceiling", -1.0).clamp(-24.0, 0.0);
    let (mut out_l, mut out_r) = limit(&sum_l, &sum_r, 1.0, ceiling, sr);
    let pre = loudness::measure(&[&out_l[..], &out_r[..]], sr).integrated_lufs;
    let mut trim_db = 0.0;
    let target = fx_val(&a.fx, "loudness", 0.0);
    if opts.normalize && target < -1.0 && target > -60.0 && pre.is_finite() && pre > -60.0 {
        // Two passes: the limiter eats some of the first gain change.
        let mut gain_db = (target - pre).clamp(-30.0, 24.0);
        for _ in 0..4 {
            let (l, r) = limit(&sum_l, &sum_r, db_to_gain(gain_db), ceiling, sr);
            let got = loudness::measure(&[&l[..], &r[..]], sr).integrated_lufs;
            out_l = l;
            out_r = r;
            if !got.is_finite() || (target - got).abs() < 0.2 {
                break;
            }
            gain_db = (gain_db + (target - got)).clamp(-30.0, 24.0);
        }
        trim_db = gain_db;
    }

    // Trim trailing digital silence past the arrangement end (keep ≥ 50 ms).
    let min_len = ((a.length_beats * spb).ceil() as usize).min(out_l.len());
    let mut len = out_l.len();
    while len > min_len && out_l[len - 1].abs() < 1e-5 && out_r[len - 1].abs() < 1e-5 {
        len -= 1;
    }
    len = (len + (0.05 * sr) as usize).min(out_l.len());
    out_l.truncate(len);
    out_r.truncate(len);

    let master = PlanarRender {
        sample_rate: sr as u32,
        duration_ms: (len as f64 / sr * 1000.0).round() as u32,
        frames: len,
        channels: vec![out_l, out_r],
    };
    Finished { master, pre_lufs: pre, trim_db }
}

/// The trim a pattern's own loudness target asks for, dB (0 without one).
/// Measuring renders it once; the answer is remembered.
pub fn pattern_trim(p: &crate::engine::TrackConfig) -> f64 {
    static KNOWN: OnceLock<Mutex<HashMap<String, f64>>> = OnceLock::new();
    if fx_val(&p.fx, "loudness", 0.0) >= -1.0 {
        return 0.0;
    }
    let key = hash_key(&[&serde_json::to_value(p).map(|v| v.to_string()).unwrap_or_default()]);
    let known = KNOWN.get_or_init(Default::default);
    let get = || known.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(db) = get().get(&key).copied() {
        return db;
    }
    let db = render_mix(&crate::engine::pattern_arrangement(p), &crate::audio::NoAudio, &MixOptions { stems: false, normalize: true }).map_or(0.0, |m| m.trim_db);
    get().insert(key, db);
    db
}

/// Per-track and master measurements for the AI (`studio_mix_analyze`).
#[derive(Debug, Serialize)]
pub struct TrackReport {
    pub track_id: String,
    pub name: String,
    pub lufs: f64,
    pub peak: f32,
    pub muted: bool,
}

pub fn track_reports(a: &Arrangement, mix: &MixResult) -> Vec<TrackReport> {
    mix.tracks
        .iter()
        .filter_map(|s| {
            let t = a.tracks.iter().find(|t| t.id == s.track_id)?;
            Some(TrackReport {
                track_id: t.id.clone(),
                name: t.name.clone(),
                lufs: (s.lufs * 10.0).round() / 10.0,
                peak: s.peak,
                muted: !crate::live::is_open(a, t),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{parse_arrangement, parse_config, render_planar_track, AutomationPoint};
    use serde_json::json;

    fn hf_ratio(ch: &[f32], sr: f64, hz: f64) -> f64 {
        // Energy above `hz` (8th-order Butterworth-ish high-pass) / total.
        use crate::dsp::util::Biquad;
        let mut hp: Vec<Biquad> = [0.51, 0.6, 0.9, 2.56].iter().map(|q| Biquad::highpass64(hz, *q, sr)).collect();
        let (mut hi, mut all) = (0.0, 0.0);
        for &x in ch {
            let x = x as f64;
            let mut y = x;
            for f in hp.iter_mut() {
                y = f.tick64(y);
            }
            hi += y * y;
            all += x * x;
        }
        hi / all.max(1e-30)
    }

    fn kit() -> serde_json::Value {
        json!({"title":"Kit","bpm":120,"steps":16,"voices":[
            {"kind":"kick","rhythm":"e4,0"},{"kind":"snare","rhythm":"e2,4"},{"kind":"hat","rhythm":"e8,1"}]})
    }

    #[test]
    fn every_kind_renders_audible_audio() {
        for kind in crate::voices::KINDS {
            if matches!(*kind, "grid" | "sample" | "sampler" | "sfkit") {
                continue;
            }
            let cfg = parse_config(&json!({"bpm":120,"steps":16,"voices":[{"kind":kind,"rhythm":"x...x...","octave":3}]})).unwrap();
            let p = render_planar_track(&cfg).unwrap();
            let peak = p.channels[0].iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!(peak > 0.01, "{kind} is silent");
            assert!(peak <= 0.95, "{kind} exceeds the ceiling: {peak}");
        }
    }

    #[test]
    fn filtered_pad_has_no_high_frequency_hash() {
        // The old engine ran L and R through one filter state, smearing a
        // Nyquist-rate rattle over every stereo voice.
        let cfg = parse_config(&json!({"bpm":100,"steps":16,"voices":[{"kind":"pad","octave":3,
            "notes":[{"step":0,"length":16,"degree":0,"octave":-1},{"step":0,"length":16,"degree":4,"octave":-1}],
            "synth":{"unison":6,"spread":1.0,"cutoff":900,"fenv":0}}]})).unwrap();
        let p = render_planar_track(&cfg).unwrap();
        for ch in &p.channels {
            let r = hf_ratio(ch, 44_100.0, 12_000.0);
            assert!(r < 1e-6, "hf ratio {r}");
        }
    }

    #[test]
    fn silence_renders_digital_silence() {
        let cfg = parse_config(&json!({"bpm":120,"steps":16,"voices":[{"kind":"lead","rhythm":""}],
            "fx":{"reverb_mix":0.3,"delay_mix":0.3,"glue":0.4}})).unwrap();
        let p = render_planar_track(&cfg).unwrap();
        assert!(p.channels.iter().flatten().all(|x| *x == 0.0));
    }

    #[test]
    fn limiter_holds_the_ceiling_and_loudness_target() {
        let mut v = kit();
        v["fx"] = json!({"loudness": -12.0, "ceiling": -1.0});
        v["voices"][0]["level"] = json!(2.0);
        let cfg = parse_config(&v).unwrap();
        let p = render_planar_track(&cfg).unwrap();
        let ceil = 10f32.powf(-1.0 / 20.0);
        let peak = p.channels.iter().flatten().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak <= ceil + 1e-4, "peak {peak}");
        let lufs = p.lufs();
        assert!((lufs + 12.0).abs() < 1.0, "lufs {lufs}");
    }

    fn arrangement(extra_tracks: serde_json::Value) -> Arrangement {
        let mut a = json!({"title":"A","bpm":120,"length_beats":16,
            "tracks":[{"id":"d","name":"Drums"},{"id":"b","name":"Bass"}],
            "clips":[{"track":"d","start":0,"length_beats":16,"pattern":kit()},
                     {"track":"b","start":0,"pattern":{"steps":16,"voices":[{"kind":"bass","rhythm":"x.x.x.x.","octave":1}]}}]});
        if let Some(t) = extra_tracks.as_array() {
            a["tracks"].as_array_mut().unwrap().extend(t.iter().cloned());
        }
        parse_arrangement(&a).unwrap()
    }

    #[test]
    fn patterns_loop_to_fill_their_clip() {
        let a = arrangement(json!([]));
        let mix = render_mix(&a, &crate::audio::NoAudio, &MixOptions::monitor()).unwrap();
        let drums = &mix.tracks[0].stem;
        let spb = 44_100.0 * 0.5;
        // Energy in the fourth bar (beats 12–16) — only there if it looped.
        let s = (12.0 * spb) as usize;
        let e = (16.0 * spb) as usize;
        let energy: f64 = drums.l[s..e].iter().map(|x| (*x as f64).powi(2)).sum();
        assert!(energy > 1.0, "clip did not loop: {energy}");
    }

    #[test]
    fn stems_are_cached_and_mute_solo_apply() {
        let mut a = arrangement(json!([]));
        let m1 = render_mix(&a, &crate::audio::NoAudio, &MixOptions::monitor()).unwrap();
        a.tracks[1].level = 0.3; // fader moves never re-render a stem
        let m2 = render_mix(&a, &crate::audio::NoAudio, &MixOptions::monitor()).unwrap();
        assert_eq!(m1.tracks[0].key, m2.tracks[0].key);
        assert_eq!(m1.tracks[1].key, m2.tracks[1].key);
        a.tracks[0].solo = true;
        let solo = render_mix(&a, &crate::audio::NoAudio, &MixOptions::export()).unwrap();
        a.tracks[0].solo = false;
        a.tracks[0].mute = true;
        let muted = render_mix(&a, &crate::audio::NoAudio, &MixOptions::export()).unwrap();
        let e = |p: &PlanarRender| p.channels[0].iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
        assert!(e(&solo.master) > 0.0 && e(&muted.master) > 0.0);
        assert!((e(&solo.master) - e(&muted.master)).abs() > 1.0);
    }

    #[test]
    fn audio_clips_play_from_the_home_sandbox() {
        let dir = std::env::temp_dir().join(format!("studio-audio-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Music")).unwrap();
        let tone: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let wav = crate::wav::encode_wav_bits(&[tone.clone(), tone], 48_000, 16);
        std::fs::write(dir.join("Music/song.wav"), wav).unwrap();
        let a = parse_arrangement(&json!({"bpm":120,"length_beats":8,
            "tracks":[{"id":"s","name":"Song","kind":"audio","level":1.0}],
            "clips":[{"track":"s","start":2,"audio":{"src":"Music/song.wav","fade_in":0.01}}]})).unwrap();
        let res = crate::audio::HomeResolver { home: dir.clone() };
        let mix = render_mix(&a, &res, &MixOptions::monitor()).unwrap();
        let stem = &mix.tracks[0].stem;
        // Silent before beat 2 (1 s at 120 BPM), audible after.
        assert!(stem.l[..44_000].iter().all(|x| *x == 0.0));
        assert!(stem.l[44_100 + 2000..44_100 + 4000].iter().any(|x| x.abs() > 0.3));
        // Escapes are refused.
        let bad = parse_arrangement(&json!({"bpm":120,"length_beats":8,"tracks":[{"id":"s"}],
            "clips":[{"track":"s","audio":{"src":"../x.wav"}}]})).unwrap();
        assert!(render_mix(&bad, &res, &MixOptions::export()).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn split_clips_continue_the_pattern() {
        // One 8-beat clip == two 4-beat clips where the second starts 4 beats
        // into the (8-beat) pattern.
        let pat = json!({"steps":32,"voices":[{"kind":"lead","octave":0,"notes":[
            {"step":0,"length":4,"degree":0},{"step":20,"length":4,"degree":7}]}]});
        let whole = parse_arrangement(&json!({"bpm":120,"length_beats":8,"tracks":[{"id":"a"}],
            "clips":[{"track":"a","start":0,"length_beats":8,"pattern":pat}]})).unwrap();
        let split = parse_arrangement(&json!({"bpm":120,"length_beats":8,"tracks":[{"id":"a"}],
            "clips":[{"track":"a","start":0,"length_beats":4,"pattern":pat},
                     {"track":"a","start":4,"length_beats":4,"offset_beats":4,"pattern":pat}]})).unwrap();
        let a = render_mix(&whole, &crate::audio::NoAudio, &MixOptions::monitor()).unwrap();
        let b = render_mix(&split, &crate::audio::NoAudio, &MixOptions::monitor()).unwrap();
        // The second note (beat 5) must be there in the split version (its
        // oscillators start elsewhere, so not to the same level).
        let spb = 22_050usize;
        let e = |s: &Stem| s.l[spb * 5..spb * 6].iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
        let (ea, eb) = (e(&a.tracks[0].stem), e(&b.tracks[0].stem));
        assert!(ea > 1.0 && (ea - eb).abs() / ea < 0.5, "whole {ea} split {eb}");
    }

    #[test]
    fn sends_feed_the_returns() {
        let mut a = arrangement(json!([]));
        a.tracks[0].sends = Some(TrackSends { reverb: 0.5, delay: 0.3 });
        let mix = render_mix(&a, &crate::audio::NoAudio, &MixOptions::monitor()).unwrap();
        assert!(mix.reverb.is_some() && mix.delay.is_some());
        let (_, rv) = mix.reverb.as_ref().unwrap();
        assert!(rv.peak() > 0.01);
    }

    #[test]
    fn track_level_automation_is_applied() {
        let mut a = arrangement(json!([]));
        a.tracks[1].mute = true;
        a.tracks[0].automation.lanes.push(AutomationLane {
            param: "track.level".into(),
            points: vec![AutomationPoint { beat: 0.0, value: 0.0 }, AutomationPoint { beat: 8.0, value: 0.0 }, AutomationPoint { beat: 8.01, value: 1.0 }],
            ..AutomationLane::default()
        });
        let mix = render_mix(&a, &crate::audio::NoAudio, &MixOptions::export()).unwrap();
        let spb = 22_050usize;
        let first: f32 = mix.master.channels[0][..spb * 7].iter().fold(0.0, |m, x| m.max(x.abs()));
        let second: f32 = mix.master.channels[0][spb * 9..spb * 15].iter().fold(0.0, |m, x| m.max(x.abs()));
        assert!(first < 1e-3 && second > 0.05, "first {first} second {second}");
    }
}
