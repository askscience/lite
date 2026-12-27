//! Several clips or notes at once: moved, copied, deleted together, and carried through
//! the clipboard as text from one instrument, or one project, to another.
//!
//! Clips are named by their `uid`, which stays while the others are cut and reordered;
//! notes by their place in the voice.

use serde::{Deserialize, Serialize};

use crate::edit::{self, clip_beats, cells, cells_to_rhythm, Durations, DEG_HI, DEG_LO};
use crate::engine::{octave_steps, rhythm_hits, Arrangement, ArrangementClip, NoteOverride, TrackConfig, VoiceConfig, BUS, MAX_CLIPS, PAD_KEY};

/// What the clipboard carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Copied {
    #[serde(rename = "lite-studio-notes")]
    Notes(Vec<CopiedNote>),
    #[serde(rename = "lite-studio-clips")]
    Clips(Vec<CopiedClip>),
}

/// A note without its instrument: `at` and `length` in steps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CopiedNote {
    pub at: f64,
    pub length: f64,
    /// A MIDI key where the tuning has twelve steps; else as many steps from 69.
    pub key: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub velocity: Option<f64>,
}

/// A clip, `row` tracks under the first one copied; its start counts from the first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CopiedClip {
    pub row: usize,
    pub clip: ArrangementClip,
}

impl Copied {
    pub fn text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn read(s: &str) -> Option<Copied> {
        serde_json::from_str(s.trim()).ok()
    }
}

/* ── notes ──────────────────────────────────────────────────── */

/// The key of a hit of a single drum, which has no pitch.
const DRUM_KEY: i32 = 60;

/// The pitches a note may have: a kit's are its pads, a drum has one.
fn reach(v: &VoiceConfig) -> (i32, i32) {
    match v.kind.as_str() {
        "drumkit" => (0, 15),
        _ if edit::is_one_drum(v) => (0, 0),
        _ => (DEG_LO, DEG_HI),
    }
}

/// The notes of a voice, those of `which` or all.
pub fn copy_notes(p: &TrackConfig, voice: usize, which: Option<&[usize]>) -> Vec<CopiedNote> {
    let Some(v) = p.voices.get(voice) else { return Vec::new() };
    let mut v = v.clone();
    edit::own_notes(&mut v, p.steps);
    let os = octave_steps(&p.tuning);
    let key = |n: &NoteOverride| match v.kind.as_str() {
        "drumkit" => PAD_KEY as i32 + n.degree.rem_euclid(16),
        _ if edit::is_one_drum(&v) => DRUM_KEY,
        _ => 69 + n.degree + os * n.octave,
    };
    let picked = v.notes.iter().enumerate().filter(|(i, _)| which.is_none_or(|w| w.contains(i)));
    picked.map(|(_, n)| CopiedNote { at: n.at(), length: n.steps(), key: key(n), velocity: n.velocity }).collect()
}

/// Writes copied notes on a voice, whatever it is: the first one at `at`, on a grid of
/// `unit` steps, or all of them where they were. The pattern grows for them up to `most` steps; what is past that
/// is left out. Their places in the voice.
pub fn paste_notes(p: &mut TrackConfig, voice: usize, notes: &[CopiedNote], at: Option<f64>, unit: f64, most: u32) -> Vec<usize> {
    let first = notes.iter().map(|n| n.at).fold(f64::INFINITY, f64::min);
    if !first.is_finite() || p.voices.len() <= voice {
        return Vec::new();
    }
    // What is off the grid stays off it.
    let by = at.map_or(0.0, |s| s - (first / unit).round() * unit);
    let last = notes.iter().map(|n| (n.at + by + 0.01).floor() + 1.0).fold(0.0, f64::max);
    while (p.steps as f64) < last && p.steps * 2 <= most {
        // Longer, with what it played where it was.
        let steps = p.steps;
        for v in &mut p.voices {
            let mut c = cells(&v.rhythm, steps);
            c.resize(steps as usize * 2, false);
            v.rhythm = cells_to_rhythm(&c);
        }
        p.steps *= 2;
    }
    let (steps, os) = (p.steps, octave_steps(&p.tuning));
    let v = &mut p.voices[voice];
    let here = notes.iter().map(|n| (n.at + by, n)).filter(|(t, _)| *t > -0.5 && t + 0.01 < steps as f64);
    edit::own_notes(v, steps);
    let from = v.notes.len();
    for (t, n) in here {
        let (degree, octave) = if v.kind == "drumkit" {
            ((n.key - PAD_KEY as i32).rem_euclid(16), 0)
        } else if edit::is_one_drum(v) {
            (v.degree, v.octave)
        } else {
            // Out of the editor's reach: by octaves until it is in.
            let mut d = n.key - 69;
            while d > DEG_HI {
                d -= os;
            }
            while d < DEG_LO {
                d += os;
            }
            (d.rem_euclid(os), d.div_euclid(os))
        };
        let o = NoteOverride { degree, octave, velocity: n.velocity, ..NoteOverride::default() }.placed(t, n.length);
        // Pasted on itself it does not sound twice.
        if !v.notes.iter().any(|m| (m.degree, m.octave) == (degree, octave) && (m.at() - o.at()).abs() < 0.01) {
            v.notes.push(o);
        }
    }
    edit::rhythm_from_notes(v, steps);
    (from..v.notes.len()).collect()
}

/// Moves notes from where they were (`before`) by steps and by pitch, together: they stop
/// when the first of them is at an edge. Up is the pad before, as they are drawn.
pub fn move_notes(v: &mut VoiceConfig, before: &[(usize, NoteOverride)], by: (f64, i32), steps: u32, os: i32) {
    let kit = v.kind == "drumkit";
    let min = before.iter().map(|(_, n)| n.at()).fold(f64::INFINITY, f64::min);
    let max = before.iter().map(|(_, n)| n.at() + n.steps()).fold(0.0, f64::max);
    let pitch = |n: &NoteOverride| if kit { n.degree.rem_euclid(16) } else { n.degree + os * n.octave };
    let (lo, hi) = (before.iter().map(|(_, n)| pitch(n)).min().unwrap_or(0), before.iter().map(|(_, n)| pitch(n)).max().unwrap_or(0));
    let (from, to) = if edit::is_one_drum(v) { (lo, hi) } else { reach(v) };
    let dx = by.0.min((steps as f64 - max).max(0.0)).max(-min);
    let dy = if kit { -by.1 } else { by.1 }.min((to - hi).max(0)).max((from - lo).min(0));
    for (i, was) in before {
        if let Some(n) = v.notes.get_mut(*i) {
            *n = NoteOverride { degree: if kit { pitch(was) } else { was.degree } + dy, ..was.clone() };
            if dx != 0.0 {
                *n = n.placed(was.at() + dx, was.steps());
            }
        }
    }
}

/// Makes notes longer or shorter together, from what they were, down to `least`.
pub fn stretch_notes(v: &mut VoiceConfig, before: &[(usize, NoteOverride)], by: f64, least: f64, steps: u32) {
    for (i, was) in before {
        if let Some(n) = v.notes.get_mut(*i) {
            let most = (steps as f64 - was.at()).max(0.05);
            let long = (was.steps() + by).max(least.min(was.steps())).min(most);
            *n = if by == 0.0 { was.clone() } else { was.placed(was.at(), long) };
        }
    }
}

/// A note is not on a grid of `unit` steps.
pub fn is_off(n: &NoteOverride, unit: f64) -> bool {
    let off = |x: f64| (x / unit - (x / unit).round()).abs() * unit > 0.004;
    off(n.at()) || off(n.steps())
}

/// Puts a note on a grid of `unit` steps, inside the pattern.
pub fn snap_note(n: &NoteOverride, unit: f64, steps: u32) -> NoteOverride {
    let on = |x: f64| (x / unit).round() * unit;
    let last = ((steps as f64 / unit - 0.01).ceil() - 1.0).max(0.0) * unit;
    n.placed(on(n.at()).min(last), on(n.steps()).max(unit))
}

pub fn delete_notes(v: &mut VoiceConfig, which: &[usize], steps: u32) {
    let mut i = 0;
    v.notes.retain(|_| {
        i += 1;
        !which.contains(&(i - 1))
    });
    edit::rhythm_from_notes(v, steps);
}

/* ── clips ──────────────────────────────────────────────────── */

pub fn clip_at(a: &Arrangement, uid: u32) -> Option<usize> {
    a.clips.iter().position(|c| c.uid == uid)
}

/// The clips were put where they are: those of others make room. `next`: the last uid given.
pub fn settle_clips(a: &mut Arrangement, which: &[u32], files: &Durations, next: &mut u32) {
    for uid in which {
        if let Some(i) = clip_at(a, *uid) {
            edit::make_room(a, i, files);
            edit::name_clips(a, next);
        }
    }
    edit::fit_length(a, files);
}

/// Where a clip was when a move began: its uid, start and track.
pub type Was = (u32, f64, usize);

/// Moves clips from where they were, by beats and by tracks, together. They stop at the
/// song's start and at the first and last track; over a bus they stay on their tracks.
pub fn move_clips(a: &mut Arrangement, before: &[Was], beats: f64, tracks: i32) {
    let first = before.iter().map(|b| b.1).fold(f64::INFINITY, f64::min);
    let beats = beats.max(-first);
    let (lo, hi) = (before.iter().map(|b| b.2 as i32).min().unwrap_or(0), before.iter().map(|b| b.2 as i32).max().unwrap_or(0));
    let mut by = tracks.min(a.tracks.len() as i32 - 1 - hi).max(-lo);
    if before.iter().any(|b| a.tracks.get((b.2 as i32 + by) as usize).is_none_or(|t| t.kind == BUS)) {
        by = 0;
    }
    for (uid, start, track) in before {
        let id = a.tracks[(*track as i32 + by) as usize].id.clone();
        if let Some(c) = a.clips.iter_mut().find(|c| c.uid == *uid) {
            c.start = start + beats;
            c.track = id;
        }
    }
}

pub fn delete_clips(a: &mut Arrangement, which: &[u32]) {
    a.clips.retain(|c| !which.contains(&c.uid));
}

pub fn copy_clips(a: &Arrangement, which: &[u32]) -> Vec<CopiedClip> {
    let picked: Vec<_> = a.clips.iter().filter(|c| which.contains(&c.uid)).filter_map(|c| Some((edit::track_of(a, c)?, c))).collect();
    let from = picked.iter().map(|(_, c)| c.start).fold(f64::INFINITY, f64::min);
    let top = picked.iter().map(|(t, _)| *t).min().unwrap_or(0);
    picked.into_iter().map(|(t, c)| CopiedClip { row: t - top, clip: ArrangementClip { start: c.start - from, uid: 0, ..c.clone() } }).collect()
}

/// Puts copied clips from `beat` on, the first row on `track`. Rows without a track, or
/// on a bus, get a new one. The uids of the new clips.
pub fn paste_clips(a: &mut Arrangement, clips: &[CopiedClip], beat: f64, track: usize, files: &Durations, next: &mut u32) -> Vec<u32> {
    // Of those made here: the row, the track.
    let mut made: Vec<(usize, String)> = Vec::new();
    let (mut new, there) = (Vec::new(), a.tracks.len());
    for c in clips.iter().take(MAX_CLIPS.saturating_sub(a.clips.len())) {
        let at = track + c.row;
        let id = match a.tracks.get(at).filter(|t| t.kind != BUS && at < there) {
            Some(t) => t.id.clone(),
            None => match made.iter().find(|m| m.0 == c.row) {
                Some(m) => m.1.clone(),
                None => {
                    let audio = c.clip.audio.as_ref();
                    let name = audio.map(|x| x.name.clone()).or(c.clip.pattern.voices.first().map(|v| edit::kind_label(&v.kind).to_string())).unwrap_or_default();
                    let t = edit::new_track(a, &name, if audio.is_some() { "audio" } else { "instrument" });
                    made.push((c.row, t.id.clone()));
                    a.tracks.push(t);
                    a.tracks[a.tracks.len() - 1].id.clone()
                }
            },
        };
        *next += 1;
        new.push(*next);
        a.clips.push(ArrangementClip { track: id, start: (beat + c.clip.start).max(0.0), uid: *next, ..c.clip.clone() });
    }
    settle_clips(a, &new, files, next);
    new
}

/// The clips again, right after themselves: together, at the first place that is free.
pub fn duplicate_clips(a: &mut Arrangement, which: &[u32], files: &Durations, next: &mut u32) -> Vec<u32> {
    let bpm = a.bpm;
    let picked: Vec<ArrangementClip> = a.clips.iter().filter(|c| which.contains(&c.uid)).cloned().collect();
    if picked.is_empty() || a.clips.len() + picked.len() > MAX_CLIPS {
        return Vec::new();
    }
    let len = |c: &ArrangementClip| clip_beats(c, bpm, files);
    let from = picked.iter().map(|c| c.start).fold(f64::INFINITY, f64::min);
    let to = picked.iter().map(|c| c.start + len(c)).fold(0.0, f64::max);
    let mut by = to - from;
    // Each turn goes past one clip that is there: it ends.
    while let Some(past) = picked.iter().find_map(|p| {
        let (s, e) = (p.start + by, p.start + by + len(p));
        a.clips.iter().find(|c| c.track == p.track && c.start < e - 1e-6 && c.start + len(c) > s + 1e-6).map(|c| c.start + len(c) - s)
    }) {
        by += past.max(1e-3);
    }
    let mut new = Vec::new();
    for c in picked {
        *next += 1;
        new.push(*next);
        a.clips.push(ArrangementClip { start: c.start + by, uid: *next, ..c });
    }
    edit::fit_length(a, files);
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> Durations {
        Durations::new()
    }

    fn song() -> (Arrangement, u32) {
        let mut a = edit::blank("t");
        for name in ["Bass", "Lead", "Pad"] {
            let i = edit::add_track(&mut a, name, edit::lead_pattern());
            a.clips[i].length_beats = Some(4.0);
        }
        let mut next = 0;
        edit::name_clips(&mut a, &mut next);
        (a, next)
    }

    fn melody(notes: &[(u32, i32)]) -> TrackConfig {
        let mut p = edit::lead_pattern();
        p.steps = 16;
        p.voices.truncate(1);
        p.voices[0].notes = notes.iter().map(|(step, degree)| NoteOverride { step: *step, length: 2, degree: *degree, octave: 0, ..NoteOverride::default() }).collect();
        p
    }

    #[test]
    fn notes_go_from_one_instrument_to_another() {
        let from = melody(&[(4, 0), (6, 3), (8, -2)]);
        let all = copy_notes(&from, 0, None);
        assert_eq!(all.iter().map(|n| (n.at, n.key)).collect::<Vec<_>>(), [(4.0, 69), (6.0, 72), (8.0, 67)]);
        assert_eq!(copy_notes(&from, 0, Some(&[1])).len(), 1);
        // Through the clipboard, as text.
        let text = Copied::Notes(all.clone()).text();
        assert_eq!(Copied::read(&text), Some(Copied::Notes(all.clone())));
        assert_eq!(Copied::read("hello"), None);
        // Another octave of the voice does not change what sounds.
        let mut to = melody(&[]);
        to.voices[0].octave = -2;
        let new = paste_notes(&mut to, 0, &all, None, 1.0, 64);
        assert_eq!((new.len(), copy_notes(&to, 0, Some(&new))), (3, all.clone()));
        // Again in the same place: nothing doubles.
        assert!(paste_notes(&mut to, 0, &all, None, 1.0, 64).is_empty());
        // From a step on, longer when it has to be.
        paste_notes(&mut to, 0, &all, Some(14.0), 1.0, 64);
        assert_eq!((to.steps, to.voices[0].notes.last().unwrap().step), (32, 18));
        // A drum hears only when; a kit takes the pads by key.
        let mut drum = edit::simple_pattern("kick");
        edit::clear(&mut drum.voices[0], 16);
        drum.steps = 16;
        paste_notes(&mut drum, 0, &all, None, 1.0, 64);
        assert_eq!(edit::starts(&drum.voices[0], 16), [4.0, 6.0, 8.0]);
        let mut kit = TrackConfig { voices: vec![edit::voice("drumkit", "")], ..TrackConfig::default() };
        kit.voices[0].notes = vec![NoteOverride { step: 0, degree: 3, ..NoteOverride::default() }];
        let pads = copy_notes(&kit, 0, None);
        assert_eq!(pads[0].key, 39);
        let mut other = kit.clone();
        other.voices[0].notes.clear();
        paste_notes(&mut other, 0, &pads, Some(5.0), 1.0, 64);
        assert_eq!((other.voices[0].notes[0].degree, other.voices[0].notes[0].step), (3, 5));
    }

    #[test]
    fn notes_move_together_and_stop_together() {
        let mut v = melody(&[(2, 0), (12, 40)]).voices.remove(0);
        let was: Vec<_> = v.notes.iter().cloned().enumerate().collect();
        move_notes(&mut v, &was, (9.0, 20), 16, 12);
        assert_eq!(v.notes.iter().map(|n| (n.step, n.degree)).collect::<Vec<_>>(), [(4, 8), (14, 48)]);
        move_notes(&mut v, &was, (-9.0, 0), 16, 12);
        assert_eq!(v.notes[1].step, 10);
        stretch_notes(&mut v, &was, 1.0, 1.0, 16);
        assert_eq!(v.notes[0].length, 3);
        delete_notes(&mut v, &[0], 16);
        assert_eq!((v.notes.len(), v.notes[0].degree), (1, 40));
    }

    #[test]
    fn notes_on_a_grid_of_64ths() {
        let mut v = melody(&[(2, 0), (12, 0)]).voices.remove(0);
        let was: Vec<_> = v.notes.iter().cloned().enumerate().collect();
        move_notes(&mut v, &was, (0.25, 0), 16, 12);
        assert_eq!(v.notes.iter().map(|n| (n.at(), n.steps())).collect::<Vec<_>>(), [(2.25, 2.0), (12.25, 2.0)]);
        stretch_notes(&mut v, &was, -9.0, 0.25, 16);
        assert_eq!((v.notes[0].steps(), v.notes[0].at()), (0.25, 2.0));
        assert!(is_off(&v.notes[0], 1.0) && !is_off(&v.notes[0], 0.25));
        assert_eq!(snap_note(&was[0].1.placed(15.8, 0.3), 1.0, 16), was[0].1.placed(15.0, 1.0));
        // A kit's pads: up is the pad before, and there are sixteen.
        let mut kit = edit::voice("drumkit", "");
        kit.notes = vec![NoteOverride { degree: 3, ..NoteOverride::default() }.placed(1.0 / 3.0, 1.0 / 3.0)];
        let was: Vec<_> = kit.notes.iter().cloned().enumerate().collect();
        move_notes(&mut kit, &was, (0.0, 1), 16, 12);
        assert_eq!(kit.notes[0].degree, 2);
        move_notes(&mut kit, &was, (0.0, -40), 16, 12);
        assert_eq!((kit.notes[0].degree, kit.notes[0].at()), (15, 1.0 / 3.0));
    }

    #[test]
    fn clips_move_together() {
        let (mut a, mut next) = song();
        let ids: Vec<u32> = a.clips.iter().map(|c| c.uid).collect();
        let was: Vec<Was> = vec![(ids[0], 0.0, 0), (ids[1], 0.0, 1)];
        // One track down: the third one's clip makes room.
        move_clips(&mut a, &was, 2.0, 5);
        settle_clips(&mut a, &ids[..2], &none(), &mut next);
        let at = |a: &Arrangement, id: u32| clip_at(a, id).map(|i| (a.clips[i].start, edit::track_of(a, &a.clips[i]).unwrap()));
        assert_eq!((at(&a, ids[0]), at(&a, ids[1])), (Some((2.0, 1)), Some((2.0, 2))));
        assert_eq!(a.clips[clip_at(&a, ids[2]).unwrap()].length_beats, Some(2.0));
        move_clips(&mut a, &was, -9.0, 0);
        assert_eq!(at(&a, ids[0]), Some((0.0, 0)));
    }

    #[test]
    fn clips_are_copied_deleted_and_doubled() {
        let (mut a, mut next) = song();
        let ids: Vec<u32> = a.clips.iter().map(|c| c.uid).collect();
        let new = duplicate_clips(&mut a, &ids[..2], &none(), &mut next);
        let starts = |a: &Arrangement, ids: &[u32]| ids.iter().map(|i| a.clips[clip_at(a, *i).unwrap()].start).collect::<Vec<_>>();
        assert_eq!(starts(&a, &new), [4.0, 4.0]);
        // The place after is taken now.
        let again = duplicate_clips(&mut a, &ids[..2], &none(), &mut next);
        assert_eq!(starts(&a, &again), [8.0, 8.0]);
        let copied = copy_clips(&a, &[ids[1], again[0]]);
        assert_eq!(copied.iter().map(|c| (c.row, c.clip.start)).collect::<Vec<_>>(), [(1, 0.0), (0, 8.0)]);
        // From the last track on: the second row has none yet.
        let pasted = paste_clips(&mut a, &copied, 20.0, 2, &none(), &mut next);
        assert_eq!((a.tracks.len(), pasted.len()), (4, 2));
        assert_eq!(starts(&a, &pasted), [20.0, 28.0]);
        delete_clips(&mut a, &pasted);
        assert_eq!(a.clips.len(), 7);
    }
}
