//! An ending for a song that stops short: its last two bars once more, fading out.

use crate::edit::{self, Durations};
use crate::engine::{envelope_at, Arrangement, AutomationPoint};
use std::collections::HashSet;

/// The beats an ending lasts.
pub const BEATS: f64 = 8.0;
/// Shorter than this, a song is still being started.
const SONG: f64 = 16.0;
/// Below this level a track is already silent.
const SILENT: f64 = 0.05;
/// How many endings there are to choose among.
pub const WAYS: usize = 3;

/// The beat the last clip ends at.
pub fn last_beat(a: &Arrangement, files: &Durations) -> f64 {
    a.clips.iter().fold(0.0, |e, c| e.max(c.start + edit::clip_beats(c, a.bpm, files)))
}

/// A track's level at a beat.
fn level(a: &Arrangement, track: usize, beat: f64) -> f64 {
    let t = &a.tracks[track];
    let points = t.automation.lanes.iter().find(|l| l.param == "track.level").map_or(&[][..], |l| &l.points);
    envelope_at(points, beat, t.level as f64)
}

/// The tracks that sound in the last bars, with how long they do there.
fn sounding(a: &Arrangement, end: f64, files: &Durations) -> Vec<(usize, f64)> {
    let solo = a.tracks.iter().any(|t| t.solo);
    let mut out = Vec::new();
    for (i, t) in a.tracks.iter().enumerate() {
        if t.mute || (solo && !t.solo) || level(a, i, end) < SILENT {
            continue;
        }
        let beats: f64 = a.clips.iter().filter(|c| c.track == t.id).map(|c| (c.start + edit::clip_beats(c, a.bpm, files) - c.start.max(end - BEATS)).max(0.0)).sum();
        if beats > 0.0 {
            out.push((i, beats));
        }
    }
    out
}

/// Whether a track is only drums.
fn drums(a: &Arrangement, track: usize) -> bool {
    let id = &a.tracks[track].id;
    let mut voices = a.clips.iter().filter(|c| &c.track == id && c.audio.is_none()).flat_map(|c| &c.pattern.voices).peekable();
    voices.peek().is_some() && voices.all(|v| v.kind == "drumkit" || edit::is_one_drum(v))
}

/// Whether the song stops at full voice.
pub fn stops_short(a: &Arrangement, files: &Durations) -> bool {
    let end = last_beat(a, files);
    end >= SONG && end + BEATS <= crate::engine::MAX_BEATS && !sounding(a, end, files).is_empty()
}

/// The song with an ending: 0 all that sounds, 1 without the drums, 2 one track alone.
/// Nothing when it does not stop short.
pub fn with_ending(a: &Arrangement, way: usize, files: &Durations) -> Option<Arrangement> {
    if !stops_short(a, files) {
        return None;
    }
    let end = last_beat(a, files);
    let heard = sounding(a, end, files);
    let soft: Vec<(usize, f64)> = heard.iter().copied().filter(|(t, _)| !drums(a, *t)).collect();
    let soft = if soft.is_empty() { heard.clone() } else { soft };
    let tracks: Vec<usize> = match way % WAYS {
        0 => heard.iter().map(|t| t.0).collect(),
        1 => soft.iter().map(|t| t.0).collect(),
        // The first of those that sound the longest.
        _ => soft.iter().copied().reduce(|x, y| if y.1 > x.1 { y } else { x }).map(|t| t.0).into_iter().collect(),
    };
    let ids: HashSet<&str> = tracks.iter().map(|t| a.tracks[*t].id.as_str()).collect();
    let mut out = a.clone();
    for c in a.clips.iter().filter(|c| ids.contains(c.track.as_str())) {
        let dur = edit::clip_beats(c, a.bpm, files);
        let from = c.start.max(end - BEATS);
        let left = c.start + dur - from;
        if left < 0.1 {
            continue;
        }
        let cut = from - c.start;
        let mut again = c.clone();
        again.uid = 0;
        again.start = from + BEATS;
        again.length_beats = Some(left);
        if let Some(x) = &mut again.audio {
            x.offset += cut * 60.0 / x.tempo(a.bpm);
        } else if cut > 0.0 {
            again.offset_beats += cut;
            again.looped = true;
        }
        out.clips.push(again);
    }
    for t in tracks {
        let at = level(a, t, end);
        let lane = edit::lane_for(&mut out.tracks[t], "track.level");
        // A new line stays out of sight: the song looks as it did.
        lane.hidden |= lane.points.is_empty();
        let points = &mut lane.points;
        points.retain(|p| p.beat < end);
        points.push(AutomationPoint { beat: end, value: at });
        points.push(AutomationPoint { beat: end + BEATS, value: 0.0 });
    }
    edit::fit_length(&mut out, files);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> (Arrangement, Durations) {
        let mut a = edit::blank("t");
        for (name, p) in [("Lead", edit::lead_pattern()), ("Pad", edit::pad_pattern())] {
            let i = edit::add_track(&mut a, name, p);
            a.clips[i].length_beats = Some(if name == "Pad" { 32.0 } else { 28.0 });
        }
        (a, Durations::new())
    }

    #[test]
    fn a_song_that_stops_gets_its_last_bars_again_and_fades() {
        let (a, f) = song();
        let b = with_ending(&a, 0, &f).unwrap();
        assert_eq!(b.clips.len(), 4);
        // The lead ended a bar earlier: so it does in the ending.
        assert_eq!((b.clips[2].start, b.clips[2].length_beats, b.clips[2].offset_beats), (32.0, Some(4.0), 24.0));
        assert_eq!((b.clips[3].start, b.clips[3].length_beats), (32.0, Some(8.0)));
        assert_eq!(last_beat(&b, &f), 40.0);
        assert!(b.length_beats >= 40.0);
        assert_eq!(level(&b, 0, 40.0), 0.0);
        assert!((level(&b, 0, 36.0) - a.tracks[0].level as f64 / 2.0).abs() < 1e-6);
        assert_eq!(level(&b, 0, 10.0), a.tracks[0].level as f64);
    }

    #[test]
    fn an_ended_song_a_new_one_and_a_silent_one_ask_for_nothing() {
        let (a, f) = song();
        assert!(with_ending(&with_ending(&a, 0, &f).unwrap(), 0, &f).is_none());
        let mut short = a.clone();
        short.clips.iter_mut().for_each(|c| c.length_beats = Some(8.0));
        assert!(!stops_short(&short, &f));
        let mut mute = a.clone();
        mute.tracks.iter_mut().for_each(|t| t.mute = true);
        assert!(!stops_short(&mute, &f));
        assert!(!stops_short(&edit::blank("t"), &f));
    }

    #[test]
    fn the_last_way_keeps_the_track_that_sounds_longest() {
        let (a, f) = song();
        let b = with_ending(&a, 2, &f).unwrap();
        assert_eq!(b.clips.len(), 3);
        assert_eq!(b.clips[2].track, a.tracks[1].id);
    }
}
