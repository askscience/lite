//! Recording: what is played on a keyboard becomes notes, what the microphone
//! hears becomes a file, and both land where they were heard.
//!
//! Latency is taken out here. Who plays follows what comes out of the
//! speakers, so a key belongs to the beat heard when it was struck
//! ([`Line::beat`]: rendered, less what the device still holds). A block of
//! the microphone is late by the time it took to fill: the start of the file
//! is counted back from the block that came with the least delay.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use lite_audio::capture::{self, SourceSpec};
use lite_audio::sink::WavWriter;

use crate::edit::{self, Durations};
use crate::engine::{self, pattern_beats, strike, Arrangement, ArrangementClip, AudioClipConfig, NoteOverride, TrackConfig, VoiceConfig};
use crate::keys::{Keyboard, Msg, Pedal};
use crate::midi::{cut, within, Note};
use crate::ring::{ring, Consumer, Producer};
use crate::rt::Line;
use crate::voices;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/* ── keys ───────────────────────────────────────────────────── */

/// What the keyboard plays, and the notes being written down.
struct Played {
    play: TrackConfig,
    writing: bool,
    /// Beats of the loop, when it goes round.
    loop_beats: Option<f64>,
    held: [Option<(f64, f64)>; 128],
    notes: Vec<Note>,
    /// A bit for each key that sounds.
    sounding: u128,
}

impl Played {
    fn end(&mut self, key: u8, beat: f64) {
        if let Some((start, velocity)) = self.held[key as usize].take() {
            // Held over the loop's end: it stops there.
            let end = if beat < start { self.loop_beats.unwrap_or(start) } else { beat };
            self.notes.push(Note { start, end: end.max(start + 0.02), key, velocity });
        }
    }
}

/// A key struck or let go: it is heard, and written down.
fn struck(p: &Mutex<Played>, line: &Line, pedal: &mut Pedal, m: Msg) {
    // The moment comes first: nothing below may delay it.
    let beat = line.beat();
    let mut p = lock(p);
    pedal.take(m, |key, vel| {
        let v = vel as f64 / 127.0;
        if let Some(voice) = p.play.voices.first() {
            let s = strike(voice, &p.play.tuning, p.play.ref_hz, key, v);
            line.strike(engine::Strike { on: vel > 0, ..s });
        }
        let bit = 1u128 << (key & 127);
        p.sounding = if vel > 0 { p.sounding | bit } else { p.sounding & !bit };
        let Some(beat) = beat.filter(|_| p.writing) else { return };
        p.end(key, beat);
        if vel > 0 {
            p.held[key as usize] = Some((beat, v));
        }
    });
}

/// The keyboards, playing the armed track: those connected, and the one on screen.
pub struct Keys {
    p: Arc<Mutex<Played>>,
    line: Line,
    board: Keyboard,
    /// Of the keyboard on screen.
    pedal: Mutex<Pedal>,
    /// Readable after a key of a connected keyboard moved.
    wake: UnixStream,
}

impl Keys {
    /// Plays `play` (one instrument) from now on.
    pub fn new(line: Line, play: TrackConfig) -> Keys {
        let p = Arc::new(Mutex::new(Played { play, writing: false, loop_beats: None, held: [None; 128], notes: Vec::new(), sounding: 0 }));
        let (mine, to) = (p.clone(), line.clone());
        let mut pedal = Pedal::default();
        let (wake, tell) = UnixStream::pair().expect("a socket pair");
        for s in [&wake, &tell] {
            let _ = s.set_nonblocking(true);
        }
        let board = Keyboard::open(move |m| {
            struck(&mine, &to, &mut pedal, m);
            // Full: the window has not looked yet, and will.
            let _ = (&tell).write(&[1]);
        });
        Keys { p, line, board, pedal: Mutex::default(), wake }
    }

    /// The keyboard on screen says something.
    pub fn play(&self, m: Msg) {
        struck(&self.p, &self.line, &mut lock(&self.pedal), m);
    }

    /// Readable when a connected keyboard was played; [`Keys::sounding`] empties it.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// The keys that sound, a bit each.
    pub fn sounding(&self) -> u128 {
        let mut buf = [0u8; 64];
        while matches!((&self.wake).read(&mut buf), Ok(n) if n > 0) {}
        lock(&self.p).sounding
    }

    pub fn names(&self) -> Vec<String> {
        self.board.names()
    }

    /// The instrument changed.
    pub fn set(&self, play: &TrackConfig) {
        let mut p = lock(&self.p);
        if p.play != *play {
            p.play = play.clone();
        }
    }

    /// Starts writing down.
    pub fn record(&self, loop_beats: Option<f64>) {
        let mut p = lock(&self.p);
        (p.writing, p.loop_beats) = (true, loop_beats);
        p.held = [None; 128];
        p.notes.clear();
    }

    /// How many notes were written.
    pub fn count(&self) -> usize {
        lock(&self.p).notes.len()
    }

    /// Stops writing at the beat heard now: the notes, in order. Call it before
    /// playback stops.
    pub fn finish(&self) -> Vec<Note> {
        let beat = self.line.beat();
        let mut p = lock(&self.p);
        for key in 0..128u8 {
            if let Some((start, _)) = p.held[key as usize] {
                p.end(key, beat.unwrap_or(start));
            }
        }
        p.writing = false;
        let mut v = std::mem::take(&mut p.notes);
        // A little early on the first beat counts; the count-in does not.
        v.retain_mut(|n| {
            let there = n.start > -0.25;
            n.start = n.start.max(0.0);
            there && n.end > n.start
        });
        v.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.key.cmp(&b.key)));
        v
    }
}

/// Writes notes on voice `voice` of a pattern, `at` beats from its start.
fn write(p: &mut TrackConfig, voice: usize, notes: impl Iterator<Item = (f64, Note)>) {
    let (steps, swing, tuning) = (p.steps, p.swing, p.tuning.clone());
    let Some(v) = p.voices.get_mut(voice) else { return };
    let kit = v.kind == "drumkit";
    if !kit && !voices::is_melodic(&v.kind) && v.kind != "grid" {
        // One drum has its steps only.
        let mut c = edit::cells(&v.rhythm, steps);
        for (at, _) in notes {
            c[((at * 4.0).round() as usize) % steps as usize] = true;
        }
        v.rhythm = edit::cells_to_rhythm(&c);
        return;
    }
    edit::own_notes(v, steps);
    for (at, n) in notes {
        let (degree, octave) = if kit { (n.key as i32 - engine::PAD_KEY as i32, 0) } else { engine::key_pitch(n.key, &tuning) };
        let mut o = NoteOverride::played(at * 4.0, (n.end - n.start) * 4.0, degree, octave, n.velocity);
        // Played on time already: the pattern's swing must not move it again.
        let late = engine::swing_offset_beats(o.step, swing) * 4.0;
        if late != 0.0 {
            o.nudge = (o.nudge - late).max(-0.5);
        }
        v.notes.push(o);
    }
    within(v, steps);
}

/// Puts played notes on track `track`: into the clips that are there, and into
/// new ones of instrument `play` elsewhere. The place of the first clip that
/// took some.
pub fn put_notes(a: &mut Arrangement, track: usize, notes: &[Note], play: &TrackConfig, files: &Durations) -> Option<usize> {
    let id = a.tracks.get(track)?.id.clone();
    let kind = play.voices.first()?.kind.clone();
    let bpm = a.bpm;
    let mut left: Vec<Note> = notes.to_vec();
    let mut first = None;
    let mut spans = Vec::new();
    for (i, c) in a.clips.iter_mut().enumerate().filter(|(_, c)| c.track == id) {
        let (start, end) = (c.start, c.start + edit::clip_beats(c, bpm, files));
        spans.push((start, end));
        let Some(v) = c.pattern.voices.iter().position(|v| v.kind == kind).filter(|_| c.audio.is_none()) else { continue };
        let once = pattern_beats(&c.pattern);
        let here: Vec<(f64, Note)> = left.extract_if(.., |n| n.start >= start - 0.05 && n.start < end - 0.05).map(|n| ((n.start - start).max(0.0) + c.offset_beats, n)).collect();
        let here: Vec<(f64, Note)> = here.into_iter().filter(|(at, _)| c.looped || *at < once).map(|(at, n)| (at % once, n)).collect();
        if !here.is_empty() {
            write(&mut c.pattern, v, here.into_iter());
            first = first.or(Some(i));
        }
    }
    spans.sort_by(|x, y| x.0.total_cmp(&y.0));
    // Between the clips, a gap at a time.
    let mut from = 0.0;
    for (start, end) in spans.into_iter().chain([(f64::INFINITY, f64::INFINITY)]) {
        let here: Vec<Note> = left.extract_if(.., |n| n.start < start - 0.05).collect();
        for (bar, bars, notes) in cut(&here) {
            if a.clips.len() >= engine::MAX_CLIPS {
                break;
            }
            let mut pattern = TrackConfig { steps: bars * 16, bpm, ..edit::emptied(play.clone()) };
            write(&mut pattern, 0, notes.into_iter().map(|n| ((n.start - bar).max(0.0), n)));
            let at: f64 = bar.max(from);
            let len = (bar + bars as f64 * 4.0).min(start) - at;
            a.clips.push(ArrangementClip { track: id.clone(), start: at, length_beats: Some(len), offset_beats: at - bar, looped: false, pattern, ..ArrangementClip::default() });
            first = first.or(Some(a.clips.len() - 1));
        }
        from = end;
    }
    edit::fit_length(a, files);
    first
}

/* ── the microphone ─────────────────────────────────────────── */

/// Where the file goes and what is known of its start.
struct Tape {
    /// Open with the first block, which says its rate.
    wav: Option<WavWriter>,
    file: PathBuf,
    path: String,
    frames: u64,
    /// The beat of the file's first frame, from the block that came soonest.
    zero: Option<f64>,
}

struct MicShared {
    quit: AtomicBool,
    ready: Arc<AtomicBool>,
    peak: AtomicU32,
    tape: Mutex<Option<Tape>>,
    monitor: Mutex<Option<Producer<f32>>>,
    failed: Mutex<Option<String>>,
}

/// The microphone, open while a track is armed for it.
pub struct Mic {
    s: Arc<MicShared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// A recording that is done.
#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    /// Relative to the home folder.
    pub path: String,
    pub seconds: f64,
    /// The beat its first frame was heard at; `None`: nothing played.
    pub zero: Option<f64>,
}

impl Mic {
    /// Opens it on a thread of its own; [`Mic::failed`] says when it cannot.
    /// `rate`: the engine's.
    pub fn open(line: Line, spec: SourceSpec, rate: u32) -> Mic {
        let s = Arc::new(MicShared {
            quit: AtomicBool::new(false),
            ready: Arc::new(AtomicBool::new(false)),
            peak: AtomicU32::new(0),
            tape: Mutex::new(None),
            monitor: Mutex::new(None),
            failed: Mutex::new(None),
        });
        let mine = s.clone();
        let thread = std::thread::Builder::new().name("studio-mic".into()).spawn(move || {
            crate::rt::go_real_time(9);
            if let Err(e) = mine.listen(&line, &spec, rate) {
                *lock(&mine.failed) = Some(e);
            }
        });
        Mic { s, thread: thread.ok() }
    }

    /// True once sound comes in: what a playback to record over waits for.
    pub fn ready(&self) -> Arc<AtomicBool> {
        self.s.ready.clone()
    }

    pub fn failed(&self) -> Option<String> {
        lock(&self.s.failed).take()
    }

    /// The loudest since the last call, 0 to 1.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.s.peak.swap(0, Ordering::Relaxed))
    }

    /// What the microphone hears, for the armed track; the one before ends.
    pub fn monitor(&self) -> Consumer<f32> {
        let (tx, rx) = ring(4096);
        *lock(&self.s.monitor) = Some(tx);
        rx
    }

    pub fn mute(&self) {
        *lock(&self.s.monitor) = None;
    }

    /// Writes from now on into `Music/Studio/Recorded/<name>.wav`.
    pub fn record(&self, home: &Path, name: &str) -> Result<(), String> {
        let folder = format!("{}/Recorded", crate::files::EXPORTS);
        let dir = home.join(&folder);
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let file = crate::files::free_name(&dir, &crate::files::slug(name), "wav");
        std::fs::File::create(dir.join(&file)).map_err(|e| format!("cannot write the recording: {e}"))?;
        *lock(&self.s.tape) = Some(Tape { wav: None, file: dir.join(&file), path: format!("{folder}/{file}"), frames: 0, zero: None });
        Ok(())
    }

    /// Ends the recording.
    pub fn finish(&self) -> Option<Take> {
        let t = lock(&self.s.tape).take()?;
        let Some(wav) = &t.wav else {
            // Not a sound came.
            let _ = std::fs::remove_file(&t.file);
            return None;
        };
        Some(Take { seconds: t.frames as f64 / wav.rate() as f64, zero: t.zero, path: t.path.clone() })
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.s.quit.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl MicShared {
    fn listen(&self, line: &Line, spec: &SourceSpec, rate: u32) -> Result<(), String> {
        let mut cap = capture::open_music(spec, rate)?;
        let from = cap.rate();
        let mut to_engine = capture::Converter::new(from, rate, 1);
        let (mut pcm, mut heard) = (Vec::new(), Vec::new());
        // The best guess of the file's start only gets better for a while; then
        // the clocks of two cards may drift apart.
        const TRUSTED: f64 = 8.0;
        let mut since_heard = 0u64;
        let mut saved = 0u64;
        while !self.quit.load(Ordering::Acquire) {
            pcm.clear();
            let n = cap.read((from / 200) as usize, &mut pcm).map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(());
            }
            let beat = line.beat();
            let peak = pcm.iter().fold(0u16, |m, s| m.max(s.unsigned_abs())) as f32 / 32768.0;
            if peak > f32::from_bits(self.peak.load(Ordering::Relaxed)) {
                self.peak.store(peak.to_bits(), Ordering::Relaxed);
            }
            if let Some(tx) = lock(&self.monitor).as_mut() {
                heard.clear();
                to_engine.process(&pcm, &mut heard);
                for s in &heard {
                    let _ = tx.push(*s as f32 / 32768.0);
                }
            }
            if let Some(t) = lock(&self.tape).as_mut() {
                if t.frames == 0 {
                    (since_heard, saved) = (0, 0);
                }
                let bad = |e| format!("cannot write the recording: {e}");
                if t.wav.is_none() {
                    t.wav = Some(WavWriter::with(&t.file, from, 1).map_err(bad)?);
                }
                let Some(wav) = &mut t.wav else { continue };
                wav.write(&pcm).map_err(bad)?;
                t.frames += pcm.len() as u64;
                if let Some(b) = beat.filter(|_| (since_heard as f64) < TRUSTED * from as f64) {
                    since_heard += pcm.len() as u64;
                    let zero = b - t.frames as f64 / from as f64 * line.bpm() / 60.0;
                    t.zero = Some(t.zero.map_or(zero, |z: f64| z.min(zero)));
                }
                // A crash loses a few seconds, not the take.
                if t.frames - saved > from as u64 * 5 {
                    saved = t.frames;
                    let _ = wav.finish();
                }
            }
            self.ready.store(true, Ordering::Release);
        }
        Ok(())
    }
}

/// Puts a recording on track `track` from beat `from`, where it was heard;
/// what it covers gives way. The place of its clip.
pub fn put_take(a: &mut Arrangement, track: usize, t: &Take, from: f64, files: &mut Durations) -> Option<usize> {
    let id = a.tracks.get(track)?.id.clone();
    let spb = 60.0 / a.bpm;
    let zero = t.zero.unwrap_or(from);
    // What was heard before (the count-in) stays in the file, before the clip.
    let start = zero.max(from);
    let offset = (start - zero) * spb;
    if t.seconds - offset < 0.05 {
        return None;
    }
    files.insert(t.path.clone(), t.seconds);
    let name = t.path.rsplit('/').next().unwrap_or("").trim_end_matches(".wav").to_string();
    a.clips.push(ArrangementClip {
        track: id,
        start,
        looped: false,
        audio: Some(AudioClipConfig { src: t.path.clone(), name, offset, fade_in: 0.005, fade_out: 0.01, ..AudioClipConfig::default() }),
        pattern: TrackConfig { voices: Vec::<VoiceConfig>::new(), ..TrackConfig::default() },
        ..ArrangementClip::default()
    });
    let i = edit::make_room(a, a.clips.len() - 1, files);
    edit::fit_length(a, files);
    Some(i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(clips: &[(f64, bool)]) -> (Arrangement, TrackConfig) {
        let play = TrackConfig { voices: vec![edit::voice("ep", "")], ..TrackConfig::default() };
        let mut a = Arrangement::default();
        edit::add_track(&mut a, "Keys", play.clone());
        let proto = a.clips.remove(0);
        a.clips.extend(clips.iter().map(|(start, looped)| ArrangementClip { start: *start, looped: *looped, ..proto.clone() }));
        (a, play)
    }

    fn note(start: f64, end: f64, key: u8) -> Note {
        Note { start, end, key, velocity: 0.5 }
    }

    #[test]
    fn notes_go_into_the_clip_that_is_there_and_new_ones_after_it() {
        let (mut a, play) = song(&[(0.0, true)]);
        let n = [note(1.03, 1.5, 69), note(4.0, 6.0, 72), note(9.1, 9.3, 60)];
        assert_eq!(put_notes(&mut a, 0, &n, &play, &Durations::new()), Some(0));
        let first = &a.clips[0].pattern.voices[0].notes;
        assert_eq!((first.len(), first[0].step, first[0].degree, first[0].octave), (1, 4, 0, 0));
        assert!((first[0].nudge - 0.12).abs() < 1e-9);
        assert_eq!(a.clips.len(), 2);
        let c = &a.clips[1];
        assert_eq!((c.start, c.length_beats, c.pattern.steps, c.pattern.voices[0].notes.len()), (4.0, Some(8.0), 32, 2));
        assert_eq!((c.pattern.voices[0].notes[1].degree, c.pattern.voices[0].notes[1].octave), (3, -1));
    }

    #[test]
    fn a_new_clip_ends_where_the_next_begins() {
        let (mut a, play) = song(&[(6.0, false)]);
        put_notes(&mut a, 0, &[note(5.0, 5.5, 60), note(6.0, 6.5, 60)], &play, &Durations::new());
        assert_eq!((a.clips.len(), a.clips[1].start, a.clips[1].length_beats), (2, 4.0, Some(2.0)));
        assert_eq!(a.clips[0].pattern.voices[0].notes.len(), 1);
    }

    #[test]
    fn a_take_starts_where_it_was_heard() {
        let (mut a, _) = song(&[]);
        a.bpm = 120.0;
        let mut files = Durations::new();
        let t = Take { path: "Music/Studio/Recorded/a.wav".into(), seconds: 10.0, zero: Some(-4.0) };
        let i = put_take(&mut a, 0, &t, 0.0, &mut files).unwrap();
        // Two seconds of count-in are skipped.
        assert_eq!((a.clips[i].start, a.clips[i].audio.as_ref().unwrap().offset), (0.0, 2.0));
        assert_eq!(edit::clip_beats(&a.clips[i], 120.0, &files), 16.0);
        let late = Take { zero: Some(8.5), ..t };
        let i = put_take(&mut a, 0, &late, 8.0, &mut files).unwrap();
        assert_eq!((a.clips[i].start, a.clips[i].audio.as_ref().unwrap().offset), (8.5, 0.0));
    }
}
