//! One sound for all the clips of a track. Every clip keeps the whole sound
//! in its pattern, which is what the engine plays and the file holds; an edit
//! of one clip's sound is made in the others too, except those that have a
//! sound of their own ([`TrackConfig::own_sound`]). Only what was edited goes
//! over: clips that differed elsewhere go on differing.

use std::collections::HashMap;

use crate::engine::{Arrangement, EffectConfig, PadConfig, TrackConfig, VoiceConfig};

/// A voice's sound: all of it but what is written.
pub fn sound_of(v: &VoiceConfig) -> VoiceConfig {
    VoiceConfig {
        kind: v.kind.clone(),
        rhythm: String::new(),
        degree: v.degree,
        octave: v.octave,
        wave: v.wave.clone(),
        notes: Vec::new(),
        level: v.level,
        pan: v.pan,
        accent: v.accent,
        synth: v.synth.clone(),
        fx: v.fx.clone(),
        pads: v.pads.clone(),
        macros: v.macros.clone(),
        midi: v.midi.clone(),
        grid: v.grid.clone(),
        soundfont: v.soundfont.clone(),
        sample: v.sample.clone(),
    }
}

/// Gives `to` the sound of `from`; what `to` plays stays.
pub fn give(from: &VoiceConfig, to: &mut VoiceConfig) {
    let (rhythm, notes) = (std::mem::take(&mut to.rhythm), std::mem::take(&mut to.notes));
    *to = VoiceConfig { rhythm, notes, ..sound_of(from) };
}

/// What changed between two maps, made in a third.
fn numbers(before: &HashMap<String, f64>, after: &HashMap<String, f64>, to: &mut HashMap<String, f64>) {
    for (k, v) in after {
        if before.get(k) != Some(v) {
            to.insert(k.clone(), *v);
        }
    }
    for k in before.keys().filter(|k| !after.contains_key(*k)) {
        to.remove(k);
    }
}

/// The same effects in the same order: then only the knobs that turned go
/// over. An effect added, moved or removed brings the whole chain.
fn chain(before: &[EffectConfig], after: &[EffectConfig], to: &mut Vec<EffectConfig>) {
    let same = |a: &[EffectConfig], b: &[EffectConfig]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.kind == b.kind);
    if before == after {
        return;
    }
    if !same(before, after) || !same(before, to) {
        *to = after.to_vec();
        return;
    }
    for ((b, a), t) in before.iter().zip(after).zip(to) {
        numbers(&b.params, &a.params, &mut t.params);
        if b.bypass != a.bypass {
            t.bypass = a.bypass;
        }
        if b.file != a.file {
            t.file = a.file.clone();
        }
        if b.state != a.state {
            t.state = a.state.clone();
        }
    }
}

fn pads(before: &[PadConfig], after: &[PadConfig], to: &mut Vec<PadConfig>) {
    if before == after {
        return;
    }
    if before.len() != after.len() || to.len() != after.len() {
        *to = after.to_vec();
        return;
    }
    for ((b, a), t) in before.iter().zip(after).zip(to) {
        if b.kind != a.kind {
            *t = a.clone();
            continue;
        }
        if b.name != a.name {
            t.name = a.name.clone();
        }
        numbers(&b.params, &a.params, &mut t.params);
        if b.level != a.level {
            t.level = a.level;
        }
        if b.pan != a.pan {
            t.pan = a.pan;
        }
        chain(&b.fx, &a.fx, &mut t.fx);
    }
}

/// Makes in `to` the edit that turned `before` into `after`.
pub fn follow(before: &VoiceConfig, after: &VoiceConfig, to: &mut VoiceConfig) {
    if before.kind != after.kind {
        return give(after, to);
    }
    macro_rules! each {
        ($($f:ident),*) => { $(if before.$f != after.$f { to.$f = after.$f.clone(); })* };
    }
    each!(degree, octave, wave, level, pan, accent, macros, midi, grid, soundfont, sample);
    numbers(&before.synth, &after.synth, &mut to.synth);
    chain(&before.fx, &after.fx, &mut to.fx);
    pads(&before.pads, &after.pads, &mut to.pads);
}

/// Where a pattern has the voice another one has at `i`: the same instrument,
/// counting those alike.
pub fn place(kinds: &[String], i: usize) -> (&str, usize) {
    (&kinds[i], kinds[..i].iter().filter(|k| **k == kinds[i]).count())
}

fn find<'a>(p: &'a mut TrackConfig, (kind, nth): (&str, usize)) -> Option<&'a mut VoiceConfig> {
    p.voices.iter_mut().filter(|v| v.kind == kind).nth(nth)
}

/// An edit of voice `i`, among voices that were of these `kinds`, made in the
/// patterns that follow.
pub fn spread<'a>(kinds: &[String], i: usize, before: &VoiceConfig, after: &VoiceConfig, to: impl Iterator<Item = &'a mut TrackConfig>) {
    if i >= kinds.len() || before == after {
        return;
    }
    for p in to.filter(|p| !p.own_sound) {
        if let Some(v) = find(p, place(kinds, i)) {
            follow(before, after, v);
        }
    }
}

/// The same for what a pattern's bus does.
pub fn spread_bus<'a>(before: &HashMap<String, f64>, after: &HashMap<String, f64>, to: impl Iterator<Item = &'a mut TrackConfig>) {
    if before != after {
        to.filter(|p| !p.own_sound).for_each(|p| numbers(before, after, &mut p.fx));
    }
}

/// `to` sounds like its track again, as `from` does.
pub fn rejoin(from: &TrackConfig, to: &mut TrackConfig) {
    let kinds: Vec<String> = to.voices.iter().map(|v| v.kind.clone()).collect();
    for (i, v) in to.voices.iter_mut().enumerate() {
        let (kind, nth) = place(&kinds, i);
        if let Some(f) = from.voices.iter().filter(|v| v.kind == kind).nth(nth).or(from.voices.get(i)) {
            give(f, v);
        }
    }
    to.fx = from.fx.clone();
    to.own_sound = false;
}

/// The patterns on the track of clip `i`, without its own.
pub fn others(a: &mut Arrangement, i: usize) -> impl Iterator<Item = &mut TrackConfig> {
    let track = a.clips.get(i).map(|c| c.track.clone()).unwrap_or_default();
    a.clips.iter_mut().enumerate().filter(move |(j, c)| *j != i && c.track == track && c.audio.is_none()).map(|(_, c)| &mut c.pattern)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::NoteOverride;

    fn voice(kind: &str, cutoff: f64) -> VoiceConfig {
        let mut v = VoiceConfig { kind: kind.into(), notes: vec![NoteOverride::default()], ..VoiceConfig::default() };
        v.synth.insert("cutoff".into(), cutoff);
        v
    }

    fn pattern(v: Vec<VoiceConfig>) -> TrackConfig {
        TrackConfig { voices: v, ..TrackConfig::default() }
    }

    #[test]
    fn an_edit_goes_to_the_clips_that_follow_and_nothing_else_does() {
        let kinds = vec!["kick".to_string(), "bass".into(), "bass".into()];
        let before = voice("bass", 500.0);
        let mut after = before.clone();
        after.synth.insert("cutoff".into(), 900.0);
        after.notes.clear();
        let mut same = pattern(vec![voice("bass", 1.0), voice("bass", 2.0)]);
        same.voices[1].synth.insert("resonance".into(), 0.7);
        let mut own = TrackConfig { own_sound: true, ..same.clone() };
        let mut other = pattern(vec![voice("bass", 3.0)]);
        spread(&kinds, 2, &before, &after, [&mut same, &mut own, &mut other].into_iter());
        assert_eq!(same.voices[0].synth["cutoff"], 1.0, "the first bass is another one");
        assert_eq!(same.voices[1].synth["cutoff"], 900.0);
        assert_eq!((same.voices[1].synth["resonance"], same.voices[1].notes.len()), (0.7, 1), "what was not edited stays");
        assert_eq!(own.voices[1].synth["cutoff"], 2.0);
        assert_eq!(other.voices[0].synth["cutoff"], 3.0, "it has no second bass");
    }

    #[test]
    fn effects_follow_by_knob_or_whole() {
        let fx = |k: &str, x: f64| EffectConfig { kind: k.into(), params: HashMap::from([("mix".to_string(), x)]), bypass: false, side: None, file: None, state: None };
        let before = VoiceConfig { fx: vec![fx("delay", 0.1), fx("reverb", 0.2)], ..voice("lead", 1.0) };
        let mut after = before.clone();
        after.fx[1].params.insert("mix".into(), 0.9);
        let mut to = VoiceConfig { fx: vec![fx("delay", 0.5), fx("reverb", 0.6)], ..voice("lead", 1.0) };
        follow(&before, &after, &mut to);
        assert_eq!((to.fx[0].params["mix"], to.fx[1].params["mix"]), (0.5, 0.9));
        let (before, mut after) = (after.clone(), after);
        after.fx.remove(0);
        follow(&before, &after, &mut to);
        assert_eq!(to.fx, after.fx);
    }

    #[test]
    fn a_clip_leaves_and_comes_back() {
        let track = pattern(vec![voice("pad", 400.0)]);
        let mut clip = TrackConfig { own_sound: true, ..pattern(vec![voice("lead", 9.0)]) };
        rejoin(&track, &mut clip);
        assert_eq!((clip.voices[0].kind.as_str(), clip.voices[0].synth["cutoff"], clip.own_sound), ("pad", 400.0, false));
        assert_eq!(clip.voices[0].notes.len(), 1, "with its own notes");
        assert!(!serde_json::to_string(&clip).unwrap().contains("own_sound"), "a file without it stays as it was");
    }
}
