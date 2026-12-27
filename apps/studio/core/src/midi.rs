//! Standard MIDI files: a file becomes tracks with clips of notes, a project
//! becomes a file. Notes keep their time and length as played, off the grid
//! too ([`NoteOverride::played`]).

use std::collections::{BTreeMap, HashMap};

use midly::num::{u15, u24, u28, u4, u7};
use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind};

use crate::edit;
use crate::engine::{self, Arrangement, ArrangementClip, NoteOverride, PadConfig, TrackConfig, VoiceConfig};
use crate::voices;

/// Ticks a quarter note in the files written.
const PPQ: u16 = 960;
/// Bars in a clip at most: what a pattern holds.
const BARS: u32 = 4;
const DRUMS: u8 = 9;

pub fn is_midi(name: &str) -> bool {
    matches!(crate::sound::ext_of(name).as_str(), "mid" | "midi")
}

/// A note of a file, in beats.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub start: f64,
    pub end: f64,
    pub key: u8,
    pub velocity: f64,
}

/// One instrument of a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub name: String,
    pub program: u8,
    pub drums: bool,
    pub notes: Vec<Note>,
}

/// What a file holds: its tempo, when it says one, and its parts.
pub fn read(bytes: &[u8]) -> Result<(Option<f64>, Vec<Part>), String> {
    let smf = Smf::parse(bytes).map_err(|e| format!("not a MIDI file: {e}"))?;
    let per_beat = match smf.header.timing {
        Timing::Metrical(t) => t.as_int().max(1) as f64,
        // Film time: seconds, at 120 beats a minute.
        Timing::Timecode(fps, sub) => fps.as_f32() as f64 * sub.max(1) as f64 / 2.0,
    };
    let mut bpm: Option<(u64, f64)> = None;
    let mut parts: BTreeMap<(usize, u8), Part> = BTreeMap::new();
    let mut names: HashMap<usize, String> = HashMap::new();
    for (ti, track) in smf.tracks.iter().enumerate() {
        let mut at = 0u64;
        // Keys down, and those let go while the pedal holds them.
        let mut down: HashMap<(u8, u8), Vec<(f64, f64)>> = HashMap::new();
        let mut pedal = [false; 16];
        let mut held: Vec<(u8, Note)> = Vec::new();
        for e in track {
            at += e.delta.as_int() as u64;
            let beat = at as f64 / per_beat;
            match e.kind {
                TrackEventKind::Meta(MetaMessage::Tempo(us)) if us.as_int() > 0 && bpm.is_none_or(|b| at < b.0) => bpm = Some((at, 60_000_000.0 / us.as_int() as f64)),
                TrackEventKind::Meta(MetaMessage::TrackName(n)) => {
                    names.entry(ti).or_insert_with(|| String::from_utf8_lossy(n).trim_matches(|c: char| c.is_control() || c.is_whitespace() || c == ':').chars().take(60).collect());
                }
                TrackEventKind::Midi { channel, message } => {
                    let ch = channel.as_int();
                    let part = parts.entry((ti, ch)).or_insert_with(|| Part { drums: ch == DRUMS, ..Part::default() });
                    match message {
                        MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => {
                            // Struck again under the pedal: the old sound ends here.
                            held.retain(|(c, n)| {
                                let again = *c == ch && n.key == key.as_int();
                                if again {
                                    part.notes.push(Note { end: beat.max(n.end), ..*n });
                                }
                                !again
                            });
                            down.entry((ch, key.as_int())).or_default().push((beat, vel.as_int() as f64 / 127.0));
                        }
                        MidiMessage::NoteOff { key, .. } | MidiMessage::NoteOn { key, .. } => {
                            let Some(v) = down.get_mut(&(ch, key.as_int())).filter(|v| !v.is_empty()) else { continue };
                            let (start, velocity) = v.remove(0);
                            let n = Note { start, end: beat, key: key.as_int(), velocity };
                            if pedal[ch as usize] && ch != DRUMS {
                                held.push((ch, n));
                            } else {
                                part.notes.push(n);
                            }
                        }
                        MidiMessage::Controller { controller, value } if controller.as_int() == 64 => {
                            pedal[ch as usize] = value.as_int() >= 64;
                            if !pedal[ch as usize] {
                                held.retain(|(c, n)| {
                                    if *c == ch {
                                        part.notes.push(Note { end: beat, ..*n });
                                    }
                                    *c != ch
                                });
                            }
                        }
                        MidiMessage::ProgramChange { program } if part.notes.is_empty() => part.program = program.as_int(),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        // Whatever was never let go ends with the track.
        let end = at as f64 / per_beat;
        let left = down.into_iter().flat_map(|((c, key), v)| v.into_iter().map(move |(start, velocity)| (c, Note { start, end, key, velocity })));
        for (c, n) in left.chain(held.into_iter().map(|(c, n)| (c, Note { end, ..n }))) {
            if let Some(p) = parts.get_mut(&(ti, c)) {
                p.notes.push(n);
            }
        }
    }
    let shared = |ti: usize| parts.iter().filter(|((t, _), p)| *t == ti && !p.notes.is_empty()).count() > 1;
    let mut out: Vec<Part> = Vec::new();
    for (&(ti, _), p) in &parts {
        if p.notes.is_empty() {
            continue;
        }
        let mut p = p.clone();
        p.notes.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.key.cmp(&b.key)));
        p.name = match names.get(&ti).filter(|n| !n.is_empty() && !shared(ti)) {
            Some(n) => n.clone(),
            None => edit::kind_label(kind_of(&p)).to_string(),
        };
        out.push(p);
    }
    if out.is_empty() {
        return Err("the MIDI file has no notes".into());
    }
    Ok((bpm.map(|b| b.1), out))
}

/// The instrument that comes closest to a General MIDI program.
fn kind_of(p: &Part) -> &'static str {
    if p.drums {
        return "drumkit";
    }
    match p.program {
        0..=7 => "ep",
        8..=15 | 112..=119 => "bell",
        16..=23 => "organ",
        24..=31 | 104..=111 => "pluck",
        32..=39 => "bass",
        40..=55 => "strings",
        56..=63 => "brass",
        64..=87 => "lead",
        _ => "pad",
    }
}

/// General MIDI drum keys: our model for each, and its name.
fn drum_of(key: u8) -> (&'static str, &'static str) {
    match key {
        ..=36 => ("kick", "Kick"),
        37 => ("rim", "Rim"),
        38 | 40 => ("snare", "Snare"),
        39 => ("clap", "Clap"),
        42 | 44 => ("hat", "Hat"),
        46 => ("hat", "Open hat"),
        41 | 43 | 45 | 47 | 48 | 50 => ("tom", "Tom"),
        49 | 52 | 55 | 57 => ("crash", "Crash"),
        51 | 53 | 59 => ("ride", "Ride"),
        54 | 69 | 70 | 82 => ("shaker", "Shaker"),
        56 => ("cowbell", "Cowbell"),
        _ => ("perc", "Perc"),
    }
}

/// The drum key a model is written as.
fn key_of(kind: &str) -> u8 {
    match kind {
        "kick" => 36,
        "snare" => 38,
        "hat" => 42,
        "clap" => 39,
        "tom" => 45,
        "rim" => 37,
        "cowbell" => 56,
        "shaker" => 70,
        "crash" => 49,
        "ride" => 51,
        _ => 63,
    }
}

/// Key 69 is the A everything is tuned from.
fn degree(key: u8) -> (i32, i32) {
    let d = key as i32 - 69;
    (d.rem_euclid(12), d.div_euclid(12))
}

/// Puts a file's parts on new tracks of `a`, from `start` on. An empty project
/// takes the file's tempo. How many tracks came.
pub fn put_in(a: &mut Arrangement, bytes: &[u8], start: f64) -> Result<usize, String> {
    let (bpm, parts) = read(bytes)?;
    if a.tracks.len() + parts.len() > engine::MAX_TRACKS {
        return Err(format!("too many tracks (max {})", engine::MAX_TRACKS));
    }
    let mut new = a.clone();
    if let (true, Some(b)) = (a.clips.is_empty(), bpm) {
        new.bpm = (b.clamp(40.0, 240.0) * 100.0).round() / 100.0;
    }
    for p in &parts {
        let voice = voice_for(p);
        let mut track = None;
        for (at, bars, notes) in cut(&p.notes) {
            let mut v = VoiceConfig { notes: Vec::new(), ..voice.clone() };
            v.notes.extend(notes.iter().map(|n| {
                let (deg, oct) = if p.drums { (pad_of(p, n.key), 0) } else { degree(n.key) };
                NoteOverride::played((n.start - at) * 4.0, (n.end - n.start) * 4.0, deg, oct, n.velocity)
            }));
            let steps = bars * 16;
            within(&mut v, steps);
            let pattern = TrackConfig { title: p.name.clone(), bpm: new.bpm, steps, voices: vec![v], ..TrackConfig::default() };
            match &track {
                None => {
                    let i = edit::add_track(&mut new, &p.name, pattern);
                    new.clips[i].start = start + at;
                    new.clips[i].looped = false;
                    track = Some(new.clips[i].track.clone());
                }
                Some(t) => new.clips.push(ArrangementClip { track: t.clone(), start: start + at, looped: false, pattern, ..ArrangementClip::default() }),
            }
        }
    }
    if new.clips.len() > engine::MAX_CLIPS || new.clips.iter().any(|c| c.start >= engine::MAX_BEATS) {
        return Err("the MIDI file is too long".into());
    }
    edit::fit_length(&mut new, &edit::Durations::new());
    *a = new;
    Ok(parts.len())
}

/// Notes just before the last bar line belong to it, not to the next bar.
pub(crate) fn within(v: &mut VoiceConfig, steps: u32) {
    for n in v.notes.iter_mut().filter(|n| n.step >= steps) {
        n.nudge += (n.step + 1 - steps) as f64;
        n.step = steps - 1;
    }
    edit::rhythm_from_notes(v, steps);
}

/// The keys of a drum part, the most played ones on the sixteen pads.
fn drum_keys(p: &Part) -> Vec<u8> {
    let mut count: BTreeMap<u8, usize> = BTreeMap::new();
    p.notes.iter().for_each(|n| *count.entry(n.key).or_default() += 1);
    let mut v: Vec<(u8, usize)> = count.into_iter().collect();
    v.sort_by_key(|k| std::cmp::Reverse(k.1));
    let mut keys: Vec<u8> = v.into_iter().take(16).map(|k| k.0).collect();
    keys.sort_unstable();
    keys
}

fn pad_of(p: &Part, key: u8) -> i32 {
    let keys = drum_keys(p);
    let same = || keys.iter().position(|k| drum_of(*k).0 == drum_of(key).0);
    keys.iter().position(|k| *k == key).or_else(same).unwrap_or(0) as i32
}

fn voice_for(p: &Part) -> VoiceConfig {
    let mut v = edit::voice(kind_of(p), "");
    if p.drums {
        let mut pads: Vec<PadConfig> = drum_keys(p).iter().map(|k| PadConfig { name: drum_of(*k).1.into(), kind: drum_of(*k).0.into(), ..PadConfig::default() }).collect();
        pads.extend(engine::default_pads().into_iter().skip(pads.len()));
        v.pads = pads;
    }
    v
}

/// Cuts a part in clips of up to [`BARS`] bars: (first beat, bars, notes).
/// Bars without notes are left out, and a cut goes where the fewest notes
/// sound across it, since a clip's notes end with it.
pub(crate) fn cut(notes: &[Note]) -> Vec<(f64, u32, Vec<Note>)> {
    let bar = |b: f64| (b / 4.0 + 0.03).floor().max(0.0) as u32;
    let mut out = Vec::new();
    let mut i = 0;
    while i < notes.len() {
        let first = bar(notes[i].start);
        let until = |n: u32| notes[i..].partition_point(|x| bar(x.start) < first + n) + i;
        let last = |n: u32| notes[i..until(n)].iter().fold(0.0f64, |e, x| e.max(x.end));
        let all = until(BARS);
        // Everything ends within: as many bars as it takes.
        let need = ((last(BARS) / 4.0 - 0.02).ceil() as u32).saturating_sub(first).clamp(1, BARS);
        let bars = if last(BARS) <= (first + BARS) as f64 * 4.0 + 0.1 {
            need
        } else {
            let across = |n: u32| notes[i..until(n)].iter().filter(|x| x.end > (first + n) as f64 * 4.0 + 0.1).count();
            (1..=BARS).rev().min_by_key(|n| across(*n)).unwrap_or(BARS)
        };
        let end = if bars == need { all.min(until(bars)) } else { until(bars) };
        out.push((first as f64 * 4.0, bars, notes[i..end].to_vec()));
        i = end;
    }
    out
}

/// The project's notes as a MIDI file: a track for each instrument.
pub fn write(a: &Arrangement) -> Result<Vec<u8>, String> {
    // One frame is one tick: the engine's own schedule, loops and swing done.
    let sr = PPQ as f64 * a.bpm / 60.0;
    let files = edit::Durations::new();
    let mut parts: Vec<(String, String, bool, Vec<(u32, bool, u8, u8)>)> = Vec::new();
    for t in &a.tracks {
        for c in a.clips.iter().filter(|c| c.track == t.id && c.audio.is_none()) {
            let beats = edit::clip_beats(c, a.bpm, &files);
            let base = (c.start * PPQ as f64).round() as u32;
            let voices = engine::note_events(&c.pattern, sr, a.bpm, beats, c.looped, c.offset_beats);
            for (v, evs) in c.pattern.voices.iter().zip(voices) {
                let drums = !voices::is_melodic(&v.kind) && v.kind != "grid";
                // Every drum of a track plays on the one drum channel.
                let id = if drums { "drums" } else { v.kind.as_str() };
                let i = parts.iter().position(|p| p.0 == t.id && p.1 == id).unwrap_or_else(|| {
                    parts.push((t.id.clone(), id.into(), drums, Vec::new()));
                    parts.len() - 1
                });
                let pads = if v.pads.is_empty() { engine::default_pads() } else { v.pads.clone() };
                for e in evs {
                    let key = match (drums, v.kind.as_str()) {
                        (true, "drumkit" | "sfkit") => key_of(pads.get(e.pad).map_or("perc", |p| p.kind.as_str())),
                        (true, k) => key_of(k),
                        _ => (69.0 + 12.0 * (e.freq / 440.0).log2()).round().clamp(0.0, 127.0) as u8,
                    };
                    let vel = (e.vel * 127.0).round().clamp(1.0, 127.0) as u8;
                    parts[i].3.push((base + e.at as u32, e.on, key, vel));
                    if drums && e.on {
                        parts[i].3.push((base + e.at as u32 + PPQ as u32 / 8, false, key, 0));
                    }
                }
            }
        }
    }
    parts.retain(|p| !p.3.is_empty());
    if parts.is_empty() {
        return Err("no notes to write".into());
    }
    let title = a.title.clone();
    let end = TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::EndOfTrack) };
    let meta = |m| TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(m) };
    let mut smf = Smf::new(Header::new(Format::Parallel, Timing::Metrical(u15::new(PPQ))));
    smf.tracks.push(vec![
        meta(MetaMessage::TrackName(title.as_bytes())),
        meta(MetaMessage::Tempo(u24::new((60_000_000.0 / a.bpm.max(1.0)).round() as u32))),
        meta(MetaMessage::TimeSignature(4, 2, 24, 8)),
        end,
    ]);
    let names: Vec<&str> = parts.iter().map(|p| a.tracks.iter().find(|t| t.id == p.0).map_or("", |t| t.name.as_str())).collect();
    let mut next = 0u8;
    for ((_, kind, drums, evs), name) in parts.iter_mut().zip(names) {
        let ch = if *drums {
            DRUMS
        } else {
            let c = next % 15;
            next += 1;
            c + (c >= DRUMS) as u8
        };
        // Let go before the next stroke at the same tick.
        evs.sort_by_key(|e| (e.0, e.1));
        let mut t = vec![meta(MetaMessage::TrackName(name.as_bytes()))];
        let mut say = |delta: u32, message| t.push(TrackEvent { delta: u28::new(delta), kind: TrackEventKind::Midi { channel: u4::new(ch), message } });
        if !*drums {
            say(0, MidiMessage::ProgramChange { program: u7::new(program_of(kind)) });
        }
        let mut at = 0;
        for (tick, on, key, vel) in evs.iter() {
            let (key, vel) = (u7::new(*key), u7::new(*vel));
            say(tick - at, if *on { MidiMessage::NoteOn { key, vel } } else { MidiMessage::NoteOff { key, vel } });
            at = *tick;
        }
        t.push(end);
        smf.tracks.push(t);
    }
    let mut out = Vec::new();
    smf.write_std(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

/// The General MIDI program of an instrument.
fn program_of(kind: &str) -> u8 {
    match kind {
        "ep" => 4,
        "bell" => 14,
        "organ" => 16,
        "pluck" => 25,
        "bass" => 33,
        "sub" => 38,
        "strings" => 48,
        "brass" => 61,
        "pad" => 88,
        "sample" | "sampler" => 0,
        _ => 80,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Vec<u8> {
        let n = |start: f64, end: f64, key: u8| Note { start, end, key, velocity: 0.8 };
        // A piano played by hand for nine bars, and drums.
        let mut piano: Vec<Note> = (0..9).flat_map(|b| [n(b as f64 * 4.0 + 0.07, b as f64 * 4.0 + 1.9, 60), n(b as f64 * 4.0 + 2.51, b as f64 * 4.0 + 3.33, 64)]).collect();
        // Held over the fourth bar line.
        piano.push(n(15.0, 17.0, 72));
        let ev = |notes: &[Note], ch: u8| {
            let mut e: Vec<(u32, bool, u8)> = notes.iter().flat_map(|n| [((n.start * 480.0) as u32, true, n.key), ((n.end * 480.0) as u32, false, n.key)]).collect();
            e.sort_unstable();
            let mut at = 0;
            let mut t: Vec<TrackEvent> = Vec::new();
            for (tick, on, key) in e {
                let m = if on { MidiMessage::NoteOn { key: u7::new(key), vel: u7::new(102) } } else { MidiMessage::NoteOn { key: u7::new(key), vel: u7::new(0) } };
                t.push(TrackEvent { delta: u28::new(tick - at), kind: TrackEventKind::Midi { channel: u4::new(ch), message: m } });
                at = tick;
            }
            t.push(TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::EndOfTrack) });
            t
        };
        let mut smf = Smf::new(Header::new(Format::Parallel, Timing::Metrical(u15::new(480))));
        let mut first = vec![TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new(500_000 * 4 / 3))) }, TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::TrackName(b"Hand")) }];
        first.extend(ev(&piano, 0));
        smf.tracks.push(first);
        smf.tracks.push(ev(&[n(0.0, 0.1, 36), n(1.0, 1.1, 38), n(2.0, 2.1, 42)], DRUMS));
        let mut out = Vec::new();
        smf.write_std(&mut out).unwrap();
        out
    }

    #[test]
    fn a_file_comes_in_as_played() {
        let mut a = edit::blank("P");
        assert_eq!(put_in(&mut a, &song(), 0.0), Ok(2));
        assert_eq!((a.bpm, a.tracks[0].name.as_str(), a.tracks[1].name.as_str()), (90.0, "Hand", "Drum Machine"));
        assert!(a.length_beats >= 36.0);
        let piano: Vec<_> = a.clips.iter().filter(|c| c.track == a.tracks[0].id).collect();
        // The cut leaves the held note whole.
        assert!(piano.iter().all(|c| c.pattern.steps <= 64 && !c.looped));
        assert!(piano.iter().all(|c| c.start != 16.0), "{:?}", piano.iter().map(|c| (c.start, c.pattern.steps)).collect::<Vec<_>>());
        assert_eq!(piano.iter().map(|c| c.pattern.voices[0].notes.len()).sum::<usize>(), 19);
        let n = &piano[0].pattern.voices[0].notes[0];
        assert!((n.step, n.degree, n.octave) == (0, 3, -1) && (n.nudge - 0.28).abs() < 0.01 && (n.exact.unwrap() - 7.32).abs() < 0.02, "{n:?}");
        let kit = &a.clips.iter().find(|c| c.track == a.tracks[1].id).unwrap().pattern.voices[0];
        assert_eq!((kit.pads[0].kind.as_str(), kit.pads[1].kind.as_str(), kit.pads[2].kind.as_str(), kit.pads.len()), ("kick", "snare", "hat", 16));
        // Saved and opened again it is the same.
        let again = engine::parse_arrangement(&serde_json::to_value(&a).unwrap()).unwrap();
        assert_eq!(again.clips[0].pattern.voices[0].notes, a.clips[0].pattern.voices[0].notes);
    }

    #[test]
    fn out_and_in_again_nothing_moves() {
        let mut a = edit::blank("P");
        put_in(&mut a, &song(), 0.0).unwrap();
        let (bpm, back) = read(&write(&a).unwrap()).unwrap();
        let (_, was) = read(&song()).unwrap();
        assert!((bpm.unwrap() - 90.0).abs() < 0.01);
        assert_eq!(back.iter().map(|p| p.notes.len()).collect::<Vec<_>>(), [19, 3]);
        for (x, y) in was[0].notes.iter().zip(&back[0].notes) {
            assert!(x.key == y.key && (x.start - y.start).abs() < 0.003 && (x.end - y.end).abs() < 0.004 && (x.velocity - y.velocity).abs() < 0.01, "{x:?} {y:?}");
        }
        assert!(back[1].drums && back[1].notes.iter().map(|n| n.key).collect::<Vec<_>>() == [36, 38, 42]);
    }

    #[test]
    fn the_pedal_holds() {
        let mut t = Vec::new();
        for (delta, message) in [
            (0, MidiMessage::Controller { controller: u7::new(64), value: u7::new(127) }),
            (0, MidiMessage::NoteOn { key: u7::new(60), vel: u7::new(90) }),
            (96, MidiMessage::NoteOff { key: u7::new(60), vel: u7::new(0) }),
            (96, MidiMessage::Controller { controller: u7::new(64), value: u7::new(0) }),
        ] {
            t.push(TrackEvent { delta: u28::new(delta), kind: TrackEventKind::Midi { channel: u4::new(2), message } });
        }
        let mut smf = Smf::new(Header::new(Format::SingleTrack, Timing::Metrical(u15::new(96))));
        smf.tracks.push(t);
        let mut b = Vec::new();
        smf.write_std(&mut b).unwrap();
        let (bpm, p) = read(&b).unwrap();
        assert_eq!((bpm, p[0].notes[0].end), (None, 2.0));
        assert!(read(b"RIFF").is_err() && read(b"").is_err());
    }
}
