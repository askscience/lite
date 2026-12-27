//! The note effects (arpeggiator, chords, scale...) of an instrument and of SynthMe: their
//! cards, and the row where the arpeggiator's steps and a chord's own notes are drawn.

use lite_studio_core::engine::MidiFxConfig;
use lite_studio_core::strip::Key;
use lite_studio_core::voices::{self, ParamDef};
use lite_studio_core::{edit, notefx};
use lite_ui::app::Cx;
use lite_ui::canvas::fill_rrect;
use lite_ui::color::fade;
use lite_ui::tiny_skia::Color;
use lite_ui::{Canvas, R};

use crate::Studio;
use crate::ui::{Hit, P};

/// The most note effects a voice has.
pub const MAX: usize = 8;
/// Under the bars: a line to turn a step on and off, one to tie it to the next.
const STRIP: f32 = 14.0;
/// How wide the row is in a card.
pub const WIDTH: f32 = 340.0;

/// Which note effect: one of the instrument in hand, or of SynthMe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NoteFx {
    pub mine: bool,
    pub i: u8,
}

impl NoteFx {
    pub fn knob(self, k: Key) -> P {
        if self.mine { P::MyMidi(self.i, k) } else { P::VMidi(self.i, k) }
    }
}

/// What a drag on the row does until it ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RowDrag {
    Bars,
    /// The steps passed over become this.
    Set(&'static str, f64),
}

/// An effect's name in the lists and on its card.
pub fn label(kind: &str) -> String {
    match kind {
        "arp" => "Arpeggiator".into(),
        "echo" => "Note echo".into(),
        "shape" => "Note shape".into(),
        _ => format!("{}{}", kind[..1].to_uppercase(), &kind[1..]),
    }
}

/// What the bars of a row can show.
pub fn lanes(kind: &str) -> &'static [&'static str] {
    match kind {
        "arp" => &["vel", "pitch", "len", "chance"],
        "chord" => &["pitch", "vel", "chance"],
        _ => &[],
    }
}

/// The parameter `lane` of column `n`.
pub fn cell(kind: &str, lane: &str, n: usize) -> Option<&'static ParamDef> {
    let key = if kind == "arp" { format!("s{:02}_{lane}", n + 1) } else { format!("n{}_{lane}", n + 1) };
    voices::midi_fx_defs(kind).iter().find(|d| d.key == key)
}

/// A lane's name: its first parameter's, without the number.
pub fn lane_label(kind: &str, lane: &str) -> &'static str {
    cell(kind, lane, 0).map_or("", |d| d.label.rsplit_once(' ').map_or(d.label, |x| x.0))
}

fn get(m: &MidiFxConfig, d: &ParamDef) -> f64 {
    m.params.get(d.key).copied().unwrap_or(d.default)
}

fn named(m: &MidiFxConfig, key: &str) -> f64 {
    voices::midi_fx_defs(&m.kind).iter().find(|d| d.key == key).map_or(0.0, |d| get(m, d))
}

/// The columns of an effect's row; 0: it has none now (a ready chord).
pub fn columns(m: &MidiFxConfig) -> usize {
    match m.kind.as_str() {
        "arp" => (named(m, "steps").round() as usize).clamp(1, voices::ARP_STEPS),
        "chord" if named(m, "shape").round() == 0.0 => (named(m, "notes").round() as usize).clamp(1, 8),
        _ => 0,
    }
}

/// The parameters with a control of their own: those of the row are drawn on it, and
/// those that count for nothing now are left out. Lists first, then knobs.
pub fn controls(m: &MidiFxConfig) -> (Vec<Key>, Vec<Key>) {
    let row = |d: &ParamDef| (0..32).any(|n| ["on", "pitch", "vel", "len", "tie", "chance"].iter().any(|l| cell(&m.kind, l, n).is_some_and(|c| c.key == d.key)));
    let idle = |d: &ParamDef| m.kind == "chord" && matches!(d.key, "notes" | "seed") && columns(m) == 0;
    let (lists, knobs): (Vec<&ParamDef>, Vec<&ParamDef>) = voices::midi_fx_defs(&m.kind).iter().filter(|d| !row(d) && !idle(d)).partition(|d| !d.choices.is_empty());
    (lists.iter().map(|d| d.key).collect(), knobs.iter().map(|d| d.key).collect())
}

/// The bars' part of the row: an arpeggiator has two lines under them.
fn bars(kind: &str, r: R) -> R {
    if kind == "arp" { (r.0, r.1, r.2, r.3 - 2.0 * STRIP - 4.0) } else { r }
}

impl Studio {
    pub fn note_fx(&self, at: NoteFx) -> Option<&MidiFxConfig> {
        let of = if at.mine { &self.my.midi } else { &self.voice()?.midi };
        of.get(at.i as usize)
    }

    /// The lane the row of `m` shows.
    pub fn row_lane_of(&self, m: &MidiFxConfig) -> &'static str {
        let all = lanes(&m.kind);
        all.get(self.row_lane as usize % all.len().max(1)).copied().unwrap_or("")
    }

    pub fn paint_note_row(&self, cv: &mut Canvas, r: R, at: NoteFx, fg: Color, c: Color) {
        let Some(m) = self.note_fx(at) else { return };
        let (n, lane) = (columns(m), self.row_lane_of(m));
        let b = bars(&m.kind, r);
        fill_rrect(cv, b.0, b.1, b.2, b.3, 8.0, fade(fg, 0.05));
        let w = r.2 / n.max(1) as f32;
        for i in 0..n {
            let Some(d) = cell(&m.kind, lane, i) else { continue };
            let on = cell(&m.kind, "on", i).is_none_or(|d| get(m, d) > 0.5);
            let of = |v: f64| ((v - d.min) / (d.max - d.min)).clamp(0.0, 1.0) as f32;
            let (v, zero) = (of(get(m, d)), if d.min < 0.0 { of(0.0) } else { 0.0 });
            let (top, low) = (b.1 + b.3 * (1.0 - v.max(zero)), b.1 + b.3 * (1.0 - v.min(zero)));
            let h = (low - top).max(2.0);
            let x = r.0 + i as f32 * w;
            // The beats are told apart, as in the step grid.
            if m.kind == "arp" && i / 4 % 2 == 1 {
                fill_rrect(cv, x, b.1, w, b.3, 0.0, fade(fg, 0.03));
            }
            fill_rrect(cv, x + 1.0, top.min(b.1 + b.3 - h), (w - 2.0).max(1.0), h, 2.0, fade(c, if on { 0.8 } else { 0.25 }));
            if m.kind == "arp" {
                let tie = cell(&m.kind, "tie", i).is_some_and(|d| get(m, d) > 0.5);
                let y = b.1 + b.3 + 4.0;
                fill_rrect(cv, x + 1.0, y, (w - 2.0).max(1.0), STRIP - 4.0, 3.0, if on { fade(c, 0.9) } else { fade(fg, 0.1) });
                // A tie reaches the step after.
                let (tx, tw) = if tie { (x + w / 2.0, w) } else { (x + 1.0, w - 2.0) };
                let tw = tw.min(r.0 + r.2 - tx).max(1.0);
                fill_rrect(cv, tx, y + STRIP + 2.0, tw, if tie { 5.0 } else { 3.0 }, 1.5, if tie { c } else { fade(fg, 0.1) });
            }
        }
    }

    /// What a press at `y` starts: drawing the bars, or turning steps on, off, tied.
    pub fn press_note_row(&self, at: NoteFx, r: R, x: f32, y: f32) -> Option<RowDrag> {
        let m = self.note_fx(at)?;
        let b = bars(&m.kind, r);
        if m.kind != "arp" || y < b.1 + b.3 + 2.0 {
            return Some(RowDrag::Bars);
        }
        let which = if y < b.1 + b.3 + 4.0 + STRIP { "on" } else { "tie" };
        let i = column(r, columns(m), x);
        Some(RowDrag::Set(which, 1.0 - get(m, cell(&m.kind, which, i)?).round()))
    }

    pub fn draw_note_row(&mut self, cx: &mut Cx<Self>, at: NoteFx, r: R, how: RowDrag, x: f32, y: f32) {
        let Some(m) = self.note_fx(at) else { return };
        let i = column(r, columns(m), x);
        let (lane, set) = match how {
            RowDrag::Bars => (self.row_lane_of(m), None),
            RowDrag::Set(which, v) => (which, Some(v)),
        };
        let Some(d) = cell(&m.kind, lane, i) else { return };
        let b = bars(&m.kind, r);
        let v = set.unwrap_or_else(|| {
            let v = d.min + (1.0 - ((y - b.1) / b.3).clamp(0.0, 1.0)) as f64 * (d.max - d.min);
            ((v / d.step).round() * d.step).clamp(d.min, d.max)
        });
        if get(m, d) != v {
            self.turned(cx, at.knob(d.key), v);
        }
        self.mark_hit(cx, Hit::NoteRow(at));
    }

    /// Writes what the note effects play in place of the notes, and takes the effects
    /// out: in every clip that shares the sound, since they share the effects.
    pub fn write_note_fx(&mut self, cx: &mut Cx<Self>) {
        let v = self.voice;
        let shared = self.arr_clip().filter(|c| !c.pattern.own_sound).map(|c| c.track.clone());
        if let Some(track) = shared {
            for c in self.arr.clips.iter_mut().filter(|c| c.track == track && !c.pattern.own_sound && c.audio.is_none()) {
                write(&mut c.pattern, v);
            }
        } else {
            self.with_pattern(|p| write(p, v));
        }
        self.picks.notes.clear();
        self.note = None;
        self.changed(cx);
    }
}

fn column(r: R, n: usize, x: f32) -> usize {
    ((x - r.0) / r.2 * n as f32).clamp(0.0, n.max(1) as f32 - 1.0) as usize
}

fn write(p: &mut lite_studio_core::engine::TrackConfig, voice: usize) {
    if p.voices.get(voice).is_none_or(|v| v.midi.is_empty()) {
        return;
    }
    let notes = notefx::written(p, voice, true);
    let steps = p.steps;
    let v = &mut p.voices[voice];
    v.notes = notes;
    v.midi.clear();
    edit::rhythm_from_notes(v, steps);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(kind: &str, params: &[(&str, f64)]) -> MidiFxConfig {
        MidiFxConfig { kind: kind.into(), params: params.iter().map(|(k, v)| (k.to_string(), *v)).collect() }
    }

    #[test]
    fn the_row_takes_its_parameters_from_the_knobs() {
        let (lists, knobs) = controls(&of("arp", &[]));
        assert_eq!((lists.len(), knobs.len()), (4, 5));
        assert_eq!(columns(&of("arp", &[("steps", 32.0)])), 32);
        assert_eq!(columns(&of("scale", &[])), 0);
    }

    #[test]
    fn only_a_chord_of_ones_own_has_a_row() {
        assert_eq!(columns(&of("chord", &[])), 0);
        let own = of("chord", &[("shape", 0.0), ("notes", 5.0)]);
        assert_eq!(columns(&own), 5);
        assert!(controls(&own).1.contains(&"notes") && !controls(&of("chord", &[])).1.contains(&"notes"));
    }

    #[test]
    fn every_lane_has_its_parameters() {
        for kind in ["arp", "chord"] {
            for lane in lanes(kind) {
                let n = if kind == "arp" { 32 } else { 8 };
                assert!((0..n).all(|i| cell(kind, lane, i).is_some()), "{kind} {lane}");
                assert!(!lane_label(kind, lane).contains(char::is_numeric));
            }
        }
    }
}
